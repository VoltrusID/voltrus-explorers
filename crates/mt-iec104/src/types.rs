//! Type identifications and causes of transmission.

use serde::{Deserialize, Serialize};

/// Type identification (the first octet of an ASDU).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TypeId(pub u8);

#[allow(missing_docs)]
impl TypeId {
    // Process information in monitor direction.
    pub const M_SP_NA_1: Self = Self(1);
    pub const M_DP_NA_1: Self = Self(3);
    pub const M_ST_NA_1: Self = Self(5);
    pub const M_BO_NA_1: Self = Self(7);
    pub const M_ME_NA_1: Self = Self(9);
    pub const M_ME_NB_1: Self = Self(11);
    pub const M_ME_NC_1: Self = Self(13);
    pub const M_IT_NA_1: Self = Self(15);
    pub const M_PS_NA_1: Self = Self(20);
    pub const M_ME_ND_1: Self = Self(21);
    pub const M_SP_TB_1: Self = Self(30);
    pub const M_DP_TB_1: Self = Self(31);
    pub const M_ST_TB_1: Self = Self(32);
    pub const M_BO_TB_1: Self = Self(33);
    pub const M_ME_TD_1: Self = Self(34);
    pub const M_ME_TE_1: Self = Self(35);
    pub const M_ME_TF_1: Self = Self(36);
    pub const M_IT_TB_1: Self = Self(37);
    pub const M_EP_TD_1: Self = Self(38);
    pub const M_EP_TE_1: Self = Self(39);
    pub const M_EP_TF_1: Self = Self(40);
    // Process information in control direction.
    pub const C_SC_NA_1: Self = Self(45);
    pub const C_DC_NA_1: Self = Self(46);
    pub const C_RC_NA_1: Self = Self(47);
    pub const C_SE_NA_1: Self = Self(48);
    pub const C_SE_NB_1: Self = Self(49);
    pub const C_SE_NC_1: Self = Self(50);
    pub const C_BO_NA_1: Self = Self(51);
    pub const C_SC_TA_1: Self = Self(58);
    pub const C_DC_TA_1: Self = Self(59);
    pub const C_RC_TA_1: Self = Self(60);
    pub const C_SE_TA_1: Self = Self(61);
    pub const C_SE_TB_1: Self = Self(62);
    pub const C_SE_TC_1: Self = Self(63);
    pub const C_BO_TA_1: Self = Self(64);
    // System information.
    pub const M_EI_NA_1: Self = Self(70);
    pub const C_IC_NA_1: Self = Self(100);
    pub const C_CI_NA_1: Self = Self(101);
    pub const C_RD_NA_1: Self = Self(102);
    pub const C_CS_NA_1: Self = Self(103);
    pub const C_TS_NA_1: Self = Self(104);
    pub const C_RP_NA_1: Self = Self(105);
    pub const C_CD_NA_1: Self = Self(106);
    pub const C_TS_TA_1: Self = Self(107);
    // Parameters.
    pub const P_ME_NA_1: Self = Self(110);
    pub const P_ME_NB_1: Self = Self(111);
    pub const P_ME_NC_1: Self = Self(112);
    pub const P_AC_NA_1: Self = Self(113);
    // File transfer.
    pub const F_FR_NA_1: Self = Self(120);
    pub const F_SR_NA_1: Self = Self(121);
    pub const F_SC_NA_1: Self = Self(122);
    pub const F_LS_NA_1: Self = Self(123);
    pub const F_AF_NA_1: Self = Self(124);
    pub const F_SG_NA_1: Self = Self(125);
    pub const F_DR_TA_1: Self = Self(126);
    pub const F_SC_NB_1: Self = Self(127);

    /// The standard mnemonic, or `None` for a type this crate does not know.
    pub fn name(self) -> Option<&'static str> {
        Some(match self.0 {
            1 => "M_SP_NA_1",
            2 => "M_SP_TA_1",
            3 => "M_DP_NA_1",
            4 => "M_DP_TA_1",
            5 => "M_ST_NA_1",
            6 => "M_ST_TA_1",
            7 => "M_BO_NA_1",
            8 => "M_BO_TA_1",
            9 => "M_ME_NA_1",
            10 => "M_ME_TA_1",
            11 => "M_ME_NB_1",
            12 => "M_ME_TB_1",
            13 => "M_ME_NC_1",
            14 => "M_ME_TC_1",
            15 => "M_IT_NA_1",
            16 => "M_IT_TA_1",
            17 => "M_EP_TA_1",
            18 => "M_EP_TB_1",
            19 => "M_EP_TC_1",
            20 => "M_PS_NA_1",
            21 => "M_ME_ND_1",
            30 => "M_SP_TB_1",
            31 => "M_DP_TB_1",
            32 => "M_ST_TB_1",
            33 => "M_BO_TB_1",
            34 => "M_ME_TD_1",
            35 => "M_ME_TE_1",
            36 => "M_ME_TF_1",
            37 => "M_IT_TB_1",
            38 => "M_EP_TD_1",
            39 => "M_EP_TE_1",
            40 => "M_EP_TF_1",
            45 => "C_SC_NA_1",
            46 => "C_DC_NA_1",
            47 => "C_RC_NA_1",
            48 => "C_SE_NA_1",
            49 => "C_SE_NB_1",
            50 => "C_SE_NC_1",
            51 => "C_BO_NA_1",
            58 => "C_SC_TA_1",
            59 => "C_DC_TA_1",
            60 => "C_RC_TA_1",
            61 => "C_SE_TA_1",
            62 => "C_SE_TB_1",
            63 => "C_SE_TC_1",
            64 => "C_BO_TA_1",
            70 => "M_EI_NA_1",
            100 => "C_IC_NA_1",
            101 => "C_CI_NA_1",
            102 => "C_RD_NA_1",
            103 => "C_CS_NA_1",
            104 => "C_TS_NA_1",
            105 => "C_RP_NA_1",
            106 => "C_CD_NA_1",
            107 => "C_TS_TA_1",
            110 => "P_ME_NA_1",
            111 => "P_ME_NB_1",
            112 => "P_ME_NC_1",
            113 => "P_AC_NA_1",
            120 => "F_FR_NA_1",
            121 => "F_SR_NA_1",
            122 => "F_SC_NA_1",
            123 => "F_LS_NA_1",
            124 => "F_AF_NA_1",
            125 => "F_SG_NA_1",
            126 => "F_DR_TA_1",
            127 => "F_SC_NB_1",
            _ => return None,
        })
    }

    /// Types of IEC 60870-5-101 that IEC 60870-5-104 does not use: the ones with the three-octet
    /// CP24Time2a time tag, the test command without time and delay acquisition.
    pub fn not_used_in_104(self) -> bool {
        matches!(
            self.0,
            2 | 4 | 6 | 8 | 10 | 12 | 14 | 16 | 17 | 18 | 19 | 104 | 106
        )
    }

    /// Process or system information in control direction (commands, interrogations, set points).
    pub fn is_command(self) -> bool {
        matches!(self.0, 45..=51 | 58..=64 | 100..=107 | 110..=113)
    }

    /// The monitor-direction type carries a CP56Time2a time tag.
    pub fn has_time_tag(self) -> bool {
        matches!(self.0, 30..=40 | 58..=64 | 103 | 107 | 126)
    }
}

impl std::fmt::Display for TypeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.name() {
            Some(n) => write!(f, "{n} ({})", self.0),
            None => write!(f, "type {}", self.0),
        }
    }
}

/// Cause of transmission: the cause (bits 1-6), P/N (negative confirm), T (test) and the
/// originator address (second octet; not present when the COT field is one octet, as 101 allows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cot {
    pub cause: u8,
    pub negative: bool,
    pub test: bool,
    pub originator: u8,
}

#[allow(missing_docs)]
pub mod cause {
    pub const PERIODIC: u8 = 1;
    pub const BACKGROUND: u8 = 2;
    pub const SPONTANEOUS: u8 = 3;
    pub const INITIALIZED: u8 = 4;
    pub const REQUEST: u8 = 5;
    pub const ACTIVATION: u8 = 6;
    pub const ACTIVATION_CON: u8 = 7;
    pub const DEACTIVATION: u8 = 8;
    pub const DEACTIVATION_CON: u8 = 9;
    pub const ACTIVATION_TERM: u8 = 10;
    pub const RETURN_REMOTE: u8 = 11;
    pub const RETURN_LOCAL: u8 = 12;
    pub const FILE: u8 = 13;
    pub const INTERROGATED_STATION: u8 = 20;
    pub const COUNTER_GENERAL: u8 = 37;
    pub const UNKNOWN_TYPE: u8 = 44;
    pub const UNKNOWN_CAUSE: u8 = 45;
    pub const UNKNOWN_CA: u8 = 46;
    pub const UNKNOWN_IOA: u8 = 47;
}

impl Cot {
    pub fn new(cause: u8) -> Self {
        Self {
            cause,
            negative: false,
            test: false,
            originator: 0,
        }
    }

    pub fn with_originator(mut self, originator: u8) -> Self {
        self.originator = originator;
        self
    }

    pub fn negative(mut self) -> Self {
        self.negative = true;
        self
    }

    pub fn first_octet(self) -> u8 {
        (self.cause & 0x3F)
            | if self.negative { 0x40 } else { 0 }
            | if self.test { 0x80 } else { 0 }
    }

    pub fn from_octets(first: u8, originator: u8) -> Self {
        Self {
            cause: first & 0x3F,
            negative: first & 0x40 != 0,
            test: first & 0x80 != 0,
            originator,
        }
    }

    /// Short name of the cause, as engineers write it (`spont`, `actcon`, `inrogen`, ...).
    pub fn cause_name(cause: u8) -> String {
        match cause {
            1 => "per/cyc".into(),
            2 => "back".into(),
            3 => "spont".into(),
            4 => "init".into(),
            5 => "req".into(),
            6 => "act".into(),
            7 => "actcon".into(),
            8 => "deact".into(),
            9 => "deactcon".into(),
            10 => "actterm".into(),
            11 => "retrem".into(),
            12 => "retloc".into(),
            13 => "file".into(),
            20 => "inrogen".into(),
            21..=36 => format!("inro{}", cause - 20),
            37 => "reqcogen".into(),
            38..=41 => format!("reqco{}", cause - 37),
            44 => "unknown type".into(),
            45 => "unknown cause".into(),
            46 => "unknown CA".into(),
            47 => "unknown IOA".into(),
            c => format!("cause {c}"),
        }
    }
}

impl std::fmt::Display for Cot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", Self::cause_name(self.cause))?;
        if self.negative {
            f.write_str(" P/N")?;
        }
        if self.test {
            f.write_str(" T")?;
        }
        if self.originator != 0 {
            write!(f, " orig {}", self.originator)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_names_and_classes() {
        assert_eq!(TypeId::M_ME_NC_1.to_string(), "M_ME_NC_1 (13)");
        assert_eq!(TypeId(99).to_string(), "type 99");
        assert!(TypeId(2).not_used_in_104() && !TypeId::M_SP_TB_1.not_used_in_104());
        assert!(TypeId::C_DC_NA_1.is_command() && !TypeId::M_DP_TB_1.is_command());
        assert!(TypeId::M_DP_TB_1.has_time_tag() && !TypeId::M_DP_NA_1.has_time_tag());
    }

    #[test]
    fn cot_bits_and_names() {
        let cot = Cot::from_octets(0xC7, 3);
        assert_eq!(
            cot,
            Cot {
                cause: 7,
                negative: true,
                test: true,
                originator: 3
            }
        );
        assert_eq!(cot.first_octet(), 0xC7);
        assert_eq!(cot.to_string(), "actcon P/N T orig 3");
        assert_eq!(Cot::cause_name(21), "inro1");
        assert_eq!(Cot::cause_name(41), "reqco4");
    }
}
