//! 核心 IPC 编解码、版本握手与长度校验。

use super::*;

#[inline]
pub(super) fn extend_i16_le_bytes(dst: &mut Vec<u8>, samples: &[i16]) {
    #[cfg(target_endian = "little")]
    {
        if !samples.is_empty() {
            let bytes = unsafe {
                std::slice::from_raw_parts(samples.as_ptr().cast::<u8>(), samples.len() * 2)
            };
            dst.extend_from_slice(bytes);
        }
    }
    #[cfg(not(target_endian = "little"))]
    {
        dst.reserve(samples.len() * 2);
        for &sample in samples {
            dst.extend_from_slice(&sample.to_le_bytes());
        }
    }
}

#[inline]
pub(super) fn decode_i16_le_bytes(raw: &[u8]) -> Vec<i16> {
    let count = raw.len() / 2;
    if count == 0 {
        return Vec::new();
    }
    #[cfg(target_endian = "little")]
    {
        let mut out = vec![0i16; count];
        unsafe {
            std::ptr::copy_nonoverlapping(raw.as_ptr(), out.as_mut_ptr().cast::<u8>(), count * 2);
        }
        out
    }
    #[cfg(not(target_endian = "little"))]
    {
        raw.chunks_exact(2)
            .map(|v| i16::from_le_bytes([v[0], v[1]]))
            .collect()
    }
}

pub(super) fn write_str(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(b);
}

pub(super) fn read_str(buf: &[u8], off: &mut usize) -> io::Result<String> {
    if *off + 4 > buf.len() {
        return Err(invalid());
    }
    let len = u32::from_le_bytes([buf[*off], buf[*off + 1], buf[*off + 2], buf[*off + 3]]) as usize;
    *off += 4;
    if *off + len > buf.len() {
        return Err(invalid());
    }
    let s = std::str::from_utf8(&buf[*off..*off + len])
        .map_err(|_| invalid())?
        .to_owned();
    *off += len;
    Ok(s)
}

pub(super) fn encode_options(entries: &[CoreOptionEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        write_str(&mut out, &e.key);
        write_str(&mut out, &e.desc);
        write_str(&mut out, &e.desc_zh);
        write_str(&mut out, &e.info);
        write_str(&mut out, &e.info_zh);
        write_str(&mut out, &e.default_value);
        write_str(&mut out, &e.current_value);
        out.extend_from_slice(&(e.values.len() as u32).to_le_bytes());
        for (i, (val, lbl)) in e.values.iter().enumerate() {
            write_str(&mut out, val);
            write_str(&mut out, lbl);
            write_str(&mut out, e.values_zh.get(i).map(String::as_str).unwrap_or(""));
        }
    }
    out
}

pub(super) fn decode_options(buf: &[u8]) -> io::Result<Vec<CoreOptionEntry>> {
    let mut off = 0;
    if buf.len() < 4 {
        return Err(invalid());
    }
    let count = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    off += 4;
    let mut out = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        let key = read_str(buf, &mut off)?;
        let desc = read_str(buf, &mut off)?;
        let desc_zh = read_str(buf, &mut off)?;
        let info = read_str(buf, &mut off)?;
        let info_zh = read_str(buf, &mut off)?;
        let default_value = read_str(buf, &mut off)?;
        let current_value = read_str(buf, &mut off)?;
        if off + 4 > buf.len() {
            return Err(invalid());
        }
        let vc = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
        off += 4;
        let mut values = Vec::with_capacity(vc.min(256));
        let mut values_zh = Vec::with_capacity(vc.min(256));
        for _ in 0..vc {
            let val = read_str(buf, &mut off)?;
            let lbl = read_str(buf, &mut off)?;
            let zh = read_str(buf, &mut off)?;
            values.push((val, lbl));
            values_zh.push(zh);
        }
        out.push(CoreOptionEntry {
            key,
            desc,
            desc_zh,
            info,
            info_zh,
            values,
            values_zh,
            default_value,
            current_value,
        });
    }
    Ok(out)
}

pub(super) fn encode_input_meta(
    sensor_mask: u8,
    descriptors: &[CoreInputDescriptor],
    controller_info: &[Vec<CoreControllerType>; MAX_CONTROLLER_PORTS],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(sensor_mask);
    let desc_len = descriptors.len().min(512);
    out.extend_from_slice(&(desc_len as u32).to_le_bytes());
    for d in descriptors.iter().take(desc_len) {
        out.extend_from_slice(&d.port.to_le_bytes());
        out.extend_from_slice(&d.device.to_le_bytes());
        out.extend_from_slice(&d.index.to_le_bytes());
        out.extend_from_slice(&d.id.to_le_bytes());
        write_str(&mut out, &d.description);
    }
    for port_types in controller_info {
        let len = port_types.len().min(64);
        out.extend_from_slice(&(len as u32).to_le_bytes());
        for t in port_types.iter().take(len) {
            out.extend_from_slice(&t.id.to_le_bytes());
            write_str(&mut out, &t.desc);
        }
    }
    out
}

pub(super) fn decode_input_meta(
    buf: &[u8],
) -> io::Result<(
    u8,
    Vec<CoreInputDescriptor>,
    [Vec<CoreControllerType>; MAX_CONTROLLER_PORTS],
)> {
    let mut off = 0usize;
    if buf.len() < 5 {
        return Err(invalid());
    }
    let sensor_mask = buf[off];
    off += 1;
    let desc_len = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
    off += 4;
    if desc_len > 1024 {
        return Err(invalid());
    }
    let mut descriptors = Vec::with_capacity(desc_len);
    for _ in 0..desc_len {
        if off + 16 > buf.len() {
            return Err(invalid());
        }
        let port = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]);
        let device = u32::from_le_bytes([buf[off + 4], buf[off + 5], buf[off + 6], buf[off + 7]]);
        let index = u32::from_le_bytes([buf[off + 8], buf[off + 9], buf[off + 10], buf[off + 11]]);
        let id = u32::from_le_bytes([buf[off + 12], buf[off + 13], buf[off + 14], buf[off + 15]]);
        off += 16;
        let description = read_str(buf, &mut off)?;
        descriptors.push(CoreInputDescriptor {
            port,
            device,
            index,
            id,
            description,
        });
    }
    let mut controller_info: [Vec<CoreControllerType>; MAX_CONTROLLER_PORTS] =
        std::array::from_fn(|_| Vec::new());
    for port_vec in &mut controller_info {
        if off + 4 > buf.len() {
            return Err(invalid());
        }
        let len = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
        off += 4;
        if len > 128 {
            return Err(invalid());
        }
        port_vec.reserve(len);
        for _ in 0..len {
            if off + 4 > buf.len() {
                return Err(invalid());
            }
            let id = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]);
            off += 4;
            let desc = read_str(buf, &mut off)?;
            port_vec.push(CoreControllerType { id, desc });
        }
    }
    Ok((sensor_mask, descriptors, controller_info))
}

pub(super) fn encode_display_opts(o: DisplayOptions) -> String {
    format!("{},{},{},{}", o.internal, o.anisotropy, o.upscale, o.msaa)
}

pub(super) fn decode_display_opts(raw: &str) -> DisplayOptions {
    let mut opts = DisplayOptions::default();
    let mut parts = raw.split(',').filter_map(|p| p.trim().parse::<u32>().ok());
    if let Some(v) = parts.next() {
        opts.internal = v.clamp(1, 8);
    }
    if let Some(v) = parts.next() {
        opts.anisotropy = v.min(4);
    }
    if let Some(v) = parts.next() {
        opts.upscale = v.min(4);
    }
    if let Some(v) = parts.next() {
        opts.msaa = v.min(3);
    }
    opts
}

pub(super) fn invalid() -> io::Error {
    io::Error::other("invalid core packet")
}
pub(super) fn send(out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > LIMIT {
        return Err(invalid());
    }
    out.write_all(&(bytes.len() as u32).to_le_bytes())?;
    out.write_all(bytes)
}
pub(super) fn number(input: &mut impl Read) -> io::Result<u32> {
    let mut b = [0; 4];
    input.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}
pub(super) fn number_u64(input: &mut impl Read) -> io::Result<u64> {
    let mut b = [0; 8];
    input.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}
pub(super) fn receive(input: &mut impl Read, max: usize) -> io::Result<Vec<u8>> {
    let len = number(input)? as usize;
    if len > max {
        return Err(invalid());
    }
    let mut data = vec![0; len];
    input.read_exact(&mut data)?;
    Ok(data)
}

pub(super) fn pack_disc(status: Option<(u32, u32)>) -> u64 {
    match status {
        Some((cur, total)) if total > 1 => {
            (1u64 << 63) | (u64::from(cur) << 32) | u64::from(total)
        }
        _ => 0,
    }
}

pub(super) fn unpack_disc(packed: u64) -> Option<(u32, u32)> {
    if packed & (1u64 << 63) == 0 {
        return None;
    }
    let cur = ((packed >> 32) & 0xFFFF_FFFF) as u32;
    let total = (packed & 0xFFFF_FFFF) as u32;
    (total > 1).then_some((cur.min(total - 1), total))
}

const POINT_VALID_BIT: u64 = 1u64 << 63;
pub(super) const POINT_PRESSED_BIT: u64 = 1u64 << 62;

pub(super) fn pack_point(point: Option<PointerInput>) -> u64 {
    match point {
        Some(p) => {
            POINT_VALID_BIT
                | if p.pressed { POINT_PRESSED_BIT } else { 0 }
                | ((p.x as u16 as u64) << 16)
                | (p.y as u16 as u64)
        }
        None => 0,
    }
}

pub(super) fn unpack_point(packed: u64) -> Option<PointerInput> {
    if packed & POINT_VALID_BIT == 0 {
        return None;
    }
    let pressed = packed & POINT_PRESSED_BIT != 0;
    let x = ((packed >> 16) & 0xFFFF) as u16 as i16;
    let y = (packed & 0xFFFF) as u16 as i16;
    Some(PointerInput { x, y, pressed })
}

#[cfg(any(unix, windows, test))]
pub(super) fn encode_ports(ports: &[ControllerInput; MAX_CONTROLLER_PORTS]) -> [u8; PORTS_WIRE_LEN] {
    let mut out = [0u8; PORTS_WIRE_LEN];
    for (i, port) in ports.iter().enumerate() {
        let off = i * PORT_WIRE_BYTES;
        out[off..off + 2].copy_from_slice(&port.buttons.to_le_bytes());
        out[off + 2..off + 4].copy_from_slice(&port.lx.to_le_bytes());
        out[off + 4..off + 6].copy_from_slice(&port.ly.to_le_bytes());
        out[off + 6..off + 8].copy_from_slice(&port.rx.to_le_bytes());
        out[off + 8..off + 10].copy_from_slice(&port.ry.to_le_bytes());
    }
    out
}

#[cfg(any(unix, windows, test))]
pub(super) fn decode_ports(buf: &[u8]) -> [ControllerInput; MAX_CONTROLLER_PORTS] {
    let mut out = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
    for (i, port) in out.iter_mut().enumerate() {
        let off = i * PORT_WIRE_BYTES;
        if off + PORT_WIRE_BYTES > buf.len() {
            break;
        }
        port.buttons = u16::from_le_bytes([buf[off], buf[off + 1]]);
        port.lx = i16::from_le_bytes([buf[off + 2], buf[off + 3]]);
        port.ly = i16::from_le_bytes([buf[off + 4], buf[off + 5]]);
        port.rx = i16::from_le_bytes([buf[off + 6], buf[off + 7]]);
        port.ry = i16::from_le_bytes([buf[off + 8], buf[off + 9]]);
    }
    out
}

#[cfg(any(unix, windows, test))]
pub(super) fn write_ipc_greeting(out: &mut impl Write) -> io::Result<()> {
    let mut buf = [0u8; 6];
    buf[..4].copy_from_slice(&IPC_PROTOCOL_MAGIC);
    buf[4..6].copy_from_slice(&IPC_PROTOCOL_VERSION.to_le_bytes());
    out.write_all(&buf)
}

#[cfg(any(unix, windows, test))]
pub(super) fn read_ipc_greeting(input: &mut impl Read) -> io::Result<()> {
    let mut buf = [0u8; 6];
    input.read_exact(&mut buf).map_err(map_handshake_io_error)?;
    if buf[..4] != IPC_PROTOCOL_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid IPC protocol magic",
        ));
    }
    let ver = u16::from_le_bytes([buf[4], buf[5]]);
    if ver != IPC_PROTOCOL_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "incompatible IPC protocol version {ver} (expected {IPC_PROTOCOL_VERSION})"
            ),
        ));
    }
    Ok(())
}

#[cfg(any(unix, windows, test))]
pub(super) fn receive_into(input: &mut impl Read, max: usize, out: &mut Vec<u8>) -> io::Result<()> {
    let len = number(input)? as usize;
    if len > max {
        return Err(invalid());
    }
    out.resize(len, 0);
    input.read_exact(out)
}
