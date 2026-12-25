use object::elf::*;

const NOP: u32 = 0xd503_201f;
const MOVZ_X0_LSL_16: u32 = 0xd2a0_0000;
const MOVK_X0: u32 = 0xf280_0000;

#[derive(Clone, Copy)]
pub enum Field {
    PageDistance(PointsAt),
    ByteDistance,
    PageOffset { scale: u32, to: PointsAt },
    ThreadOffsetHigh,
    Branch { bits: u32, shift: u32 },
    DescriptorPage,
    DescriptorLoad,
    DescriptorCall,
}

#[derive(Clone, Copy)]
pub enum PointsAt {
    Symbol,
    GotSlot,
    ThreadOffset,
}

fn signed(v: i128, bits: u32) -> Option<u32> {
    let half = 1i128 << (bits - 1);
    (-half..half)
        .contains(&v)
        .then_some((v & ((1 << bits) - 1)) as u32)
}

fn adr(imm: u32) -> u32 {
    ((imm & 3) << 29) | ((imm >> 2) << 5)
}

impl Field {
    pub fn of(r_type: RelocationType) -> Option<Field> {
        use PointsAt::*;
        let offset = |scale, to| Field::PageOffset { scale, to };
        Some(match r_type {
            R_AARCH64_ADR_PREL_PG_HI21 => Field::PageDistance(Symbol),
            R_AARCH64_ADR_GOT_PAGE | R_AARCH64_TLSIE_ADR_GOTTPREL_PAGE21 => {
                Field::PageDistance(GotSlot)
            }
            R_AARCH64_ADR_PREL_LO21 => Field::ByteDistance,
            R_AARCH64_ADD_ABS_LO12_NC | R_AARCH64_LDST8_ABS_LO12_NC => offset(0, Symbol),
            R_AARCH64_LDST16_ABS_LO12_NC => offset(1, Symbol),
            R_AARCH64_LDST32_ABS_LO12_NC => offset(2, Symbol),
            R_AARCH64_LDST64_ABS_LO12_NC => offset(3, Symbol),
            R_AARCH64_LDST128_ABS_LO12_NC => offset(4, Symbol),
            R_AARCH64_LD64_GOT_LO12_NC | R_AARCH64_TLSIE_LD64_GOTTPREL_LO12_NC => {
                offset(3, GotSlot)
            }
            R_AARCH64_TLSLE_ADD_TPREL_HI12 => Field::ThreadOffsetHigh,
            R_AARCH64_TLSLE_ADD_TPREL_LO12_NC | R_AARCH64_TLSLE_LDST8_TPREL_LO12_NC => {
                offset(0, ThreadOffset)
            }
            R_AARCH64_TLSLE_LDST16_TPREL_LO12_NC => offset(1, ThreadOffset),
            R_AARCH64_TLSLE_LDST32_TPREL_LO12_NC => offset(2, ThreadOffset),
            R_AARCH64_TLSLE_LDST64_TPREL_LO12_NC => offset(3, ThreadOffset),
            R_AARCH64_TLSLE_LDST128_TPREL_LO12_NC => offset(4, ThreadOffset),
            R_AARCH64_CALL26 | R_AARCH64_JUMP26 => Field::Branch { bits: 26, shift: 0 },
            R_AARCH64_CONDBR19 | R_AARCH64_LD_PREL_LO19 => Field::Branch { bits: 19, shift: 5 },
            R_AARCH64_TSTBR14 => Field::Branch { bits: 14, shift: 5 },
            R_AARCH64_TLSDESC_ADR_PAGE21 => Field::DescriptorPage,
            R_AARCH64_TLSDESC_LD64_LO12 => Field::DescriptorLoad,
            R_AARCH64_TLSDESC_ADD_LO12 | R_AARCH64_TLSDESC_CALL => Field::DescriptorCall,
            _ => return None,
        })
    }

    pub fn is_branch(self) -> bool {
        matches!(self, Field::Branch { .. })
    }

    pub fn points_at(self) -> PointsAt {
        match self {
            Field::PageDistance(to) | Field::PageOffset { to, .. } => to,
            Field::ThreadOffsetHigh | Field::DescriptorPage | Field::DescriptorLoad => {
                PointsAt::ThreadOffset
            }
            _ => PointsAt::Symbol,
        }
    }

    pub fn patched(self, old: u32, target: i128, place: i128) -> Option<u32> {
        let in_two_steps = |bits: u32| (0..1i128 << bits).contains(&target);
        Some(match self {
            Field::PageDistance(_) => old | adr(signed((target >> 12) - (place >> 12), 21)?),
            Field::ByteDistance => old | adr(signed(target - place, 21)?),
            Field::PageOffset { scale, .. } => {
                let offset = (target & 0xfff) as u32;
                if offset & ((1 << scale) - 1) != 0 {
                    return None;
                }
                old | ((offset >> scale) << 10)
            }
            Field::ThreadOffsetHigh if in_two_steps(24) => {
                old | ((((target >> 12) & 0xfff) as u32) << 10)
            }
            Field::Branch { bits, shift } => {
                let distance = target - place;
                if distance & 3 != 0 {
                    return None;
                }
                old | (signed(distance >> 2, bits)? << shift)
            }
            Field::DescriptorPage if in_two_steps(32) => {
                MOVZ_X0_LSL_16 | ((((target >> 16) & 0xffff) as u32) << 5)
            }
            Field::DescriptorLoad if in_two_steps(32) => {
                MOVK_X0 | (((target & 0xffff) as u32) << 5)
            }
            Field::DescriptorCall => NOP,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patched(r_type: RelocationType, old: u32, target: i128, place: i128) -> Option<u32> {
        Field::of(r_type).unwrap().patched(old, target, place)
    }

    #[test]
    fn fields_match_the_instruction_encodings() {
        let adrp_x0 = 0x9000_0000;
        let page = R_AARCH64_ADR_PREL_PG_HI21;
        assert_eq!(patched(page, adrp_x0, 0x5123, 0x1ffc), Some(0x9000_0020));
        assert_eq!(patched(page, adrp_x0, 0x1123, 0x2ffc), Some(0xf0ff_ffe0));
        let bl = 0x9400_0000;
        let call = R_AARCH64_CALL26;
        assert_eq!(patched(call, bl, 0x1008, 0x1000), Some(0x9400_0002));
        assert_eq!(patched(call, bl, 0x0ffc, 0x1000), Some(0x97ff_ffff));
        let ldr_x1_x0 = 0xf940_0001;
        let load = R_AARCH64_LDST64_ABS_LO12_NC;
        assert_eq!(patched(load, ldr_x1_x0, 0x7010, 0), Some(0xf940_0801));
        let add_x0_x0 = 0x9100_0000;
        let add = R_AARCH64_ADD_ABS_LO12_NC;
        assert_eq!(patched(add, add_x0_x0, 0x7123, 0), Some(0x9104_8c00));
    }

    #[test]
    fn values_that_do_not_fit_are_refused() {
        assert_eq!(patched(R_AARCH64_CALL26, 0, 1 << 27, 0), None);
        assert_eq!(patched(R_AARCH64_CALL26, 0, 2, 0), None);
        assert_eq!(patched(R_AARCH64_ADR_PREL_PG_HI21, 0, 1 << 32, 0), None);
        assert_eq!(patched(R_AARCH64_LDST64_ABS_LO12_NC, 0, 0x1004, 0), None);
        assert_eq!(patched(R_AARCH64_TLSLE_ADD_TPREL_HI12, 0, 1 << 24, 0), None);
        assert_eq!(patched(R_AARCH64_CONDBR19, 0, 1 << 20, 0), None);
    }
}
