//! Repository state alone cannot attribute a successful write to us.

#[derive(Clone, Copy, Debug)]
pub(crate) enum End {
    NotStarted,
    Zero,
    Nonzero,
    Interrupted,
}

/// The caller supplies proof appropriate to the exit, never merely a desired
/// state observed after an ordinary failure or before the write was attempted.
pub(crate) fn proven(end: End, zero_proof: bool, interrupted_proof: bool) -> bool {
    match end {
        End::Zero => zero_proof,
        End::Interrupted => interrupted_proof,
        End::NotStarted | End::Nonzero => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn attribution_table() {
        for end in [End::NotStarted, End::Zero, End::Nonzero, End::Interrupted] {
            for zero in [false, true] {
                for interrupted in [false, true] {
                    assert_eq!(
                        proven(end, zero, interrupted),
                        match end {
                            End::Zero => zero,
                            End::Interrupted => interrupted,
                            _ => false,
                        }
                    );
                }
            }
        }
    }
}
