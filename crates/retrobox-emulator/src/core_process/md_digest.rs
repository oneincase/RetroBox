//! Genesis Plus GX 51348f6 serializes native pointers in YM2612SaveContext
//! and Z80_Regs. Relocate only these fields in the disposable DIGEST buffer.
//! Never modify user saves or the live core. Offsets are for the 64-bit
//! little-endian 1.7.6 state layout with the standard YM2612 backend.
const IRQ: usize = 144_574;
const CHANNEL: usize = 140_652;
const STRIDE: usize = 400;
const FIELDS: [usize; 9] = [0, 80, 160, 240, 336, 344, 352, 360, 368];
const BUILD: &str = "Genesis Plus GX@v1.7.4 51348f6";

pub fn normalize(
    state: &mut [u8],
    identity: &str,
    irq: Option<u64>,
) -> Result<(), &'static str> {
    const ERROR: &str = "未验证的 Genesis Plus GX 联机状态布局";
    if identity != BUILD
        || state.len() != 1_036_288
        || !state.starts_with(b"GENPLUS-GX 1.7.6")
        || !cfg!(all(target_pointer_width = "64", target_endian = "little"))
    {
        return Err(ERROR);
    }
    let read = |i| u64::from_le_bytes(state[i..i + 8].try_into().unwrap());
    let anchor = irq.filter(|ptr| *ptr != 0).ok_or(ERROR)?;
    if read(IRQ) != anchor {
        return Err(ERROR);
    }
    for i in (0..6)
        .flat_map(|ch| FIELDS.map(|field| CHANNEL + STRIDE * ch + field))
        .chain([IRQ])
    {
        let ptr = u64::from_le_bytes(state[i..i + 8].try_into().unwrap());
        // FM algorithm 5 deliberately uses a null connect1.
        if ptr != 0 {
            state[i..i + 8].copy_from_slice(&ptr.wrapping_sub(anchor).to_le_bytes());
        }
    }
    Ok(())
}

#[cfg(all(test, target_pointer_width = "64", target_endian = "little"))]
mod tests {
    use super::*;

    fn sample(anchor: u64) -> Vec<u8> {
        let mut state = vec![0; 1_036_288];
        state[..16].copy_from_slice(b"GENPLUS-GX 1.7.6");
        state[IRQ..IRQ + 8].copy_from_slice(&anchor.to_le_bytes());
        for ch in 0..6 {
            let base = CHANNEL + STRIDE * ch;
            for field in FIELDS {
                if ch == 2 && field == 336 {
                    continue;
                }
                let i = base + field;
                state[i..i + 8].copy_from_slice(&(anchor + i as u64).to_le_bytes());
            }
        }
        state
    }

    #[test]
    fn relocation_preserves_fm_routing_registers_and_ram() {
        let mut a = sample(0x10000000);
        let mut b = sample(0x20000000);
        assert_ne!(a, b);
        normalize(&mut a, BUILD, Some(0x10000000)).unwrap();
        normalize(&mut b, BUILD, Some(0x20000000)).unwrap();
        assert_eq!(a, b);
        for offset in [16, CHANNEL + 8, CHANNEL + 352, IRQ - 1, IRQ + 8] {
            let mut changed = sample(0x20000000);
            changed[offset] ^= 4;
            normalize(&mut changed, BUILD, Some(0x20000000)).unwrap();
            assert_ne!(a, changed);
        }
    }

    #[test]
    fn rejects_unknown_layout_without_modifying_state() {
        let mut state = sample(1234);
        let original = state.clone();
        assert!(normalize(&mut state, BUILD, None).is_err());
        assert!(normalize(&mut state, BUILD, Some(5678)).is_err());
        assert!(normalize(&mut state, "other", Some(1234)).is_err());
        assert!(normalize(&mut state[..32], BUILD, Some(1234)).is_err());
        assert_eq!(state, original);
        state[15] = b'7';
        assert!(normalize(&mut state, BUILD, Some(1234)).is_err());
    }
}
