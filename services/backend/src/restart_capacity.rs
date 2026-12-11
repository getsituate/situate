use crate::{Error, Limits, Result};

const MAX_RESTART_ALLOWANCE: i64 = 1_000_000_000;

#[derive(Default)]
pub(crate) struct RestartUsage {
    pub old_retained: i64,
    pub successor_staged: i64,
}

/// The caller determines the reservation and whether it authorizes the target in
/// the upload transaction. Unrelated targets get no credit for the new unit.
pub(crate) fn check_staging(
    limits: Limits,
    total: i64,
    staged: i64,
    bytes: i64,
    restart: RestartUsage,
    target_is_successor: bool,
) -> Result<()> {
    if !(0..=total).contains(&staged)
        || !(0..=staged).contains(&restart.successor_staged)
        || !(0..=total - staged).contains(&restart.old_retained)
    {
        return Err(Error::CorruptData);
    }
    if bytes <= 0 {
        return Err(Error::Invalid("ciphertext length"));
    }
    let successor = if target_is_successor {
        restart
            .successor_staged
            .checked_add(bytes)
            .ok_or(Error::Capacity("staged ciphertext"))?
    } else {
        restart.successor_staged
    };
    let occupied = successor
        .min(restart.old_retained)
        .min(MAX_RESTART_ALLOWANCE);
    let limit_charge = bytes - occupied;
    if total
        .checked_add(limit_charge)
        .is_none_or(|value| value > limits.account_bytes)
    {
        return Err(Error::Capacity("account ciphertext"));
    }
    if staged
        .checked_add(limit_charge)
        .is_none_or(|value| value > limits.staging_bytes)
    {
        return Err(Error::Capacity("staged ciphertext"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(account: i64, staging: i64) -> Limits {
        Limits {
            account_bytes: account,
            staging_bytes: staging,
        }
    }

    #[test]
    fn full_copy_can_be_staged_without_freeing_the_old_charge() {
        let check = |bytes| {
            check_staging(
                limits(100, 100),
                199,
                99,
                bytes,
                RestartUsage {
                    old_retained: 100,
                    successor_staged: 99,
                },
                true,
            )
        };
        assert!(check(1).is_ok());
        assert!(matches!(
            check(2),
            Err(Error::Capacity("account ciphertext"))
        ));
    }

    #[test]
    fn unrelated_upload_can_use_ordinary_capacity_but_not_unused_credit() {
        let check = |bytes| {
            check_staging(
                limits(100, 100),
                87,
                7,
                bytes,
                RestartUsage {
                    old_retained: 80,
                    successor_staged: 7,
                },
                false,
            )
        };
        assert!(check(20).is_ok());
        assert!(matches!(
            check(21),
            Err(Error::Capacity("account ciphertext"))
        ));
    }

    #[test]
    fn allowance_cannot_exceed_one_decimal_gigabyte() {
        let check = |bytes| {
            check_staging(
                limits(1_200_000_000, 1_200_000_000),
                2_199_999_999,
                999_999_999,
                bytes,
                RestartUsage {
                    old_retained: 1_200_000_000,
                    successor_staged: 999_999_999,
                },
                true,
            )
        };
        assert!(check(1).is_ok());
        assert!(matches!(
            check(2),
            Err(Error::Capacity("account ciphertext"))
        ));
    }

    #[test]
    fn charges_staging_past_the_occupied_allowance() {
        let check = |bytes| {
            check_staging(
                limits(100, 20),
                19,
                9,
                bytes,
                RestartUsage {
                    old_retained: 10,
                    successor_staged: 9,
                },
                true,
            )
        };
        assert!(check(21).is_ok());
        assert!(matches!(
            check(22),
            Err(Error::Capacity("staged ciphertext"))
        ));
    }

    #[test]
    fn refusing_extra_usage_does_not_depend_on_counter_wrap() {
        assert!(matches!(
            check_staging(
                limits(i64::MAX, i64::MAX),
                i64::MAX,
                i64::MAX,
                1,
                RestartUsage::default(),
                false
            ),
            Err(Error::Capacity("account ciphertext"))
        ));
        assert!(matches!(
            check_staging(
                limits(100, 100),
                4,
                3,
                1,
                RestartUsage {
                    old_retained: 2,
                    successor_staged: 0,
                },
                true
            ),
            Err(Error::CorruptData)
        ));
    }
}
