// Four-state primitives.  The cycle simulator's `Val` and `Sig` store these bits
// directly, so the operator tables here are not decoration: they decide what a
// net carrying x or z actually means to every expression that reads it.
#![allow(dead_code)]

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bit {
    Zero,
    One,
    X,
    Z,
}

impl Bit {
    pub fn as_char(self) -> char {
        match self {
            Self::Zero => '0',
            Self::One => '1',
            Self::X => 'x',
            Self::Z => 'z',
        }
    }

    pub fn not(self) -> Self {
        match self {
            Self::Zero => Self::One,
            Self::One => Self::Zero,
            Self::X | Self::Z => Self::X,
        }
    }

    pub fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Zero, _) | (_, Self::Zero) => Self::Zero,
            (Self::One, Self::One) => Self::One,
            _ => Self::X,
        }
    }

    pub fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::One, _) | (_, Self::One) => Self::One,
            (Self::Zero, Self::Zero) => Self::Zero,
            _ => Self::X,
        }
    }

    pub fn xor(self, other: Self) -> Self {
        match (self, other) {
            (Self::Zero, Self::Zero) | (Self::One, Self::One) => Self::Zero,
            (Self::Zero, Self::One) | (Self::One, Self::Zero) => Self::One,
            _ => Self::X,
        }
    }

    // Equal-strength wire resolution; drive strengths and other net types are
    // deliberately outside this operation's contract.
    pub fn resolve(self, other: Self) -> Self {
        match (self, other) {
            (Self::Z, b) | (b, Self::Z) => b,
            (Self::Zero, Self::Zero) => Self::Zero,
            (Self::One, Self::One) => Self::One,
            _ => Self::X,
        }
    }

    /// The bitwise merger of LRM 11.4.11 (Table 11-1), which is what a conditional
    /// operator falls back to when its predicate is unknown: a result bit is known
    /// only where both branches agree on it.
    ///
    /// This is deliberately not `and`.  `and` answers "is every operand asserted"
    /// and therefore returns 0 as soon as one operand is 0 - correct for a gate and
    /// wrong for a merger, where x against 0 is x because a branch that might be 1
    /// is being merged with a branch that is definitely 0.
    pub fn merge_unknown_pred(self, other: Self) -> Self {
        // Icarus 12 merges with "agree or it is unknown": `1'bz ? 1'bz : 1'b0`
        // is x, and `unk ? 4'b00z0 : 4'b0000` is 00x0.  IEEE 1364-2005 Table
        // 11-1 is a little gentler and merges 0 against z to 0; the reference
        // simulator this suite is measured against does not, and the suite
        // follows the reference rather than inventing a third behaviour.
        if self == other { self } else { Self::X }
    }

    pub fn conditional(self, when_true: Self, when_false: Self) -> Self {
        match self {
            Self::Zero => when_false,
            Self::One => when_true,
            Self::X | Self::Z if when_true == when_false => when_true,
            Self::X | Self::Z => Self::X,
        }
    }

    pub fn posedge_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Zero, Self::One | Self::X | Self::Z) | (Self::X | Self::Z, Self::One)
        )
    }

    pub fn negedge_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::One, Self::Zero | Self::X | Self::Z) | (Self::X | Self::Z, Self::Zero)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogicVec {
    // Least-significant bit first.
    bits: Vec<Bit>,
}

impl LogicVec {
    pub fn new(bits: Vec<Bit>) -> Result<Self, &'static str> {
        if bits.is_empty() {
            return Err("four-state value must have at least one bit");
        }
        Ok(Self { bits })
    }

    pub fn bits(&self) -> &[Bit] {
        &self.bits
    }

    pub fn binary(&self) -> String {
        self.bits.iter().rev().map(|b| b.as_char()).collect()
    }

    pub fn resize(&self, width: usize, sign_extend: bool) -> Result<Self, &'static str> {
        if width == 0 {
            return Err("four-state value must have at least one bit");
        }
        let mut bits = self.bits.clone();
        let fill = if sign_extend {
            *bits.last().unwrap()
        } else {
            Bit::Zero
        };
        bits.resize(width, fill);
        Ok(Self { bits })
    }

    pub fn resolve(width: usize, drivers: &[Self]) -> Result<Self, &'static str> {
        if width == 0 {
            return Err("net must have at least one bit");
        }
        if drivers.iter().any(|driver| driver.bits.len() != width) {
            return Err("driver width does not match net width");
        }
        let mut bits = vec![Bit::Z; width];
        for driver in drivers {
            for (resolved, driven) in bits.iter_mut().zip(&driver.bits) {
                *resolved = resolved.resolve(*driven);
            }
        }
        Ok(Self { bits })
    }

    pub fn logical_eq(&self, other: &Self) -> Result<Bit, &'static str> {
        if self.bits.len() != other.bits.len() {
            return Err("equality operands must have equal width");
        }
        let mut unknown = false;
        for (a, b) in self.bits.iter().zip(&other.bits) {
            match (*a, *b) {
                (Bit::Zero, Bit::One) | (Bit::One, Bit::Zero) => return Ok(Bit::Zero),
                (Bit::X | Bit::Z, _) | (_, Bit::X | Bit::Z) => unknown = true,
                _ => {}
            }
        }
        Ok(if unknown { Bit::X } else { Bit::One })
    }
}

#[cfg(test)]
mod tests {
    use super::{Bit::*, LogicVec};

    #[test]
    fn vectors_resize_and_resolve_without_losing_unknowns() {
        let v = LogicVec::new(vec![One, Z, X]).unwrap();
        assert_eq!(v.binary(), "xz1");
        assert_eq!(v.resize(5, true).unwrap().binary(), "xxxz1");
        assert_eq!(v.resize(5, false).unwrap().binary(), "00xz1");
        assert_eq!(v.resize(2, false).unwrap().binary(), "z1");
        assert_eq!(LogicVec::resolve(3, &[]).unwrap().binary(), "zzz");
        let a = LogicVec::new(vec![Z, Zero, One]).unwrap();
        let b = LogicVec::new(vec![One, One, Z]).unwrap();
        assert_eq!(LogicVec::resolve(3, &[a, b]).unwrap().binary(), "1x1");
        assert!(LogicVec::new(vec![]).is_err());
        assert!(v.resize(0, false).is_err());
        assert!(LogicVec::resolve(2, &[v]).is_err());
    }

    #[test]
    fn an_unknown_predicate_merges_branches_instead_of_choosing_one() {
        // LRM 11.4.11 Table 11-1, read as branch-against-branch.
        assert_eq!(Zero.merge_unknown_pred(Zero), Zero);
        assert_eq!(One.merge_unknown_pred(One), One);
        assert_eq!(Zero.merge_unknown_pred(One), X);
        assert_eq!(One.merge_unknown_pred(Zero), X);
        // Icarus is stricter than LRM Table 11-1 here: it calls 0 against z a
        // disagreement, and the suite follows the reference simulator.
        assert_eq!(Zero.merge_unknown_pred(Z), X);
        assert_eq!(Z.merge_unknown_pred(Zero), X);
        assert_eq!(One.merge_unknown_pred(Z), X);
        assert_eq!(Z.merge_unknown_pred(One), X);
        assert_eq!(Z.merge_unknown_pred(Z), Z);
        assert_eq!(X.merge_unknown_pred(Z), X);
        assert_eq!(X.merge_unknown_pred(Zero), X);
        assert_eq!(Z.merge_unknown_pred(X), X);
    }

    #[test]
    fn logical_equality_known_mismatch_dominates_unknown() {
        let a = LogicVec::new(vec![X, Zero]).unwrap();
        let b = LogicVec::new(vec![Z, One]).unwrap();
        let c = LogicVec::new(vec![Z, Zero]).unwrap();
        assert_eq!(a.logical_eq(&b), Ok(Zero));
        assert_eq!(a.logical_eq(&c), Ok(X));
        assert!(a.logical_eq(&LogicVec::new(vec![Zero]).unwrap()).is_err());
    }
}
