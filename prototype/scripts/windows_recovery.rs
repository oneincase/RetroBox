use super::{fs, invalid, io, metadata, Path, PathBuf};
pub const PENDING: &str = ".retrobox-pending-v1";

// Allocate real clusters before publication. Metadata operations during a
// rollback must have room even if another process fills the destination.
pub struct Reserve(PathBuf);
impl Reserve {
    pub fn allocate(work: &Path) -> io::Result<Self> {
        let path = work.join("rollback-space");
        let mut file = fs::File::create_new(&path)?;
        let reserve = Self(path);
        use std::io::Write;
        let buffer = [0x5au8; 65536];
        for _ in 0..32 {
            file.write_all(&buffer)?;
        }
        file.sync_all()?;
        Ok(reserve)
    }
}
impl Drop for Reserve {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn flush_copy(from: &Path, to: &Path) -> io::Result<()> {
    fs::copy(from, to)?;
    fs::OpenOptions::new().write(true).open(to)?.sync_all()
}

pub fn check_path(base: &Path, rel: &Path) -> io::Result<()> {
    let mut dir = base.to_owned();
    for part in rel.parent().unwrap().components() {
        dir.push(part);
        if metadata(&dir)?.is_some_and(|m| !m.is_dir()) {
            return Err(invalid("unsafe recovery path"));
        }
    }
    if metadata(&base.join(rel))?.is_some_and(|m| !m.is_file()) {
        return Err(invalid("unexpected recovery object"));
    }
    Ok(())
}

// Use only paths from the package inventory, never paths supplied by the journal.
pub fn recover(dst: &Path, files: &[PathBuf]) -> io::Result<()> {
    let pending = dst.join(PENDING);
    if metadata(&pending)?.is_none() {
        return Ok(());
    }
    let id = fs::read_to_string(&pending)?;
    let suffix = id
        .strip_prefix(".retrobox-rollback-")
        .ok_or_else(|| invalid("invalid transaction"))?;
    if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return Err(invalid("invalid transaction id"));
    }
    let work = dst.parent().unwrap().join(id);
    let next = work.join("next");
    let previous = work.join("previous");
    for path in [&work, &next, &previous] {
        if !metadata(path)?.is_some_and(|m| m.is_dir()) {
            return Err(invalid("missing recovery tree"));
        }
    }
    let journal = work.join("transaction.txt");
    if !metadata(&journal)?.is_some_and(|m| m.is_file()) {
        return Err(invalid("missing transaction"));
    }
    let plan = fs::read_to_string(&journal)?;
    let mut lines = plan.lines();
    if lines.next() != Some(format!("target {}", dst.display()).as_str()) {
        return Err(invalid("recovery destination mismatch"));
    }
    let mut replace = Vec::new();
    for rel in files {
        let line = lines
            .next()
            .ok_or_else(|| invalid("incomplete transaction"))?;
        let (action, name) = line
            .split_once(' ')
            .ok_or_else(|| invalid("missing recovery entry"))?;
        if !matches!(action, "replace" | "add") || name != rel.to_string_lossy() {
            return Err(invalid("retry with the original update package"));
        }
        for base in [dst, &next, &previous] {
            check_path(base, rel)?;
        }
        if action == "replace"
            && !previous.join(rel).try_exists()?
            && (!next.join(rel).try_exists()? || !dst.join(rel).try_exists()?)
        {
            return Err(invalid("missing original"));
        }
        replace.push(action == "replace");
    }
    if lines.next() != Some("applying") {
        return Err(invalid("wrong or incomplete recovery inventory"));
    }
    let reserve = work.join("rollback-space");
    if metadata(&reserve)?.is_some_and(|m| m.is_file()) {
        fs::remove_file(reserve)?;
    }
    for (rel, existing) in files.iter().zip(&replace).rev() {
        let live = dst.join(rel);
        let old = previous.join(rel);
        let staged = next.join(rel);
        // An absent staging file means the replacement reached the destination.
        // Power loss between the two renames is handled by the next pass.
        if !staged.try_exists()? && live.try_exists()? {
            fs::rename(&live, &staged)?;
        }
        if *existing && !live.try_exists()? {
            fs::hard_link(&old, &live).or_else(|_| fs::rename(&old, &live))?;
        }
    }
    if !replace.contains(&true) {
        for rel in files.iter().rev() {
            for dir in rel
                .ancestors()
                .skip(1)
                .take_while(|d| !d.as_os_str().is_empty())
            {
                let _ = fs::remove_dir(dst.join(dir));
            }
        }
    }
    fs::rename(pending, work.join("restored"))?;
    Ok(())
}
