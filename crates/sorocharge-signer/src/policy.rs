//! A payer-side spending policy, shared by the payment clients.
//!
//! A payment client builds and signs whatever charge a resource server's
//! challenge names: an amount, an asset contract and a recipient. The
//! library's audience is autonomous agents paying for resources, so a
//! malicious or compromised server could otherwise name its own price, in any
//! token the agent holds, to any address. [`SpendingPolicy`] is the agent's
//! own ceiling, checked against the [`ChargeParams`] a challenge resolved to,
//! before anything is signed.
//!
//! It lives here, in the crate both protocol adapters already depend on, so
//! the x402 and MPP clients can share one policy type instead of growing two
//! that drift apart.

use core::fmt;
use std::collections::{BTreeMap, BTreeSet};

use crate::entry::{Address, ChargeParams};

/// The most a payer client is willing to sign for, checked before signing.
///
/// A policy has three parts:
///
/// - **Allowed assets, each with a maximum per payment.** A charge in an
///   asset contract that is not listed is refused, and so is a charge above
///   its asset's maximum. Amounts are base units (`i128`, as SEP-41 transfer
///   amounts are), so a maximum is only meaningful for the asset it is set
///   on, which is why there is no single cross-asset limit.
/// - **Allowed recipients (optional).** When any are listed, a charge to
///   anyone else is refused. When none are listed, any recipient is allowed.
/// - **Nothing else is implied.** The network, scheme and fee checks a
///   client already performs still apply; the policy only adds limits.
///
/// # The default refuses every payment
///
/// [`SpendingPolicy::default`] (equivalently [`SpendingPolicy::deny_all`])
/// allows no asset, so a client built with it signs nothing until assets are
/// allowed with [`allow_asset`](Self::allow_asset). That is deliberate:
/// spending without a ceiling must be a decision, not an oversight. Signing
/// whatever a server asks for is still available, but only by opting in with
/// [`SpendingPolicy::permissive`].
///
/// # Example
///
/// ```
/// use sorocharge_signer::{parse_address, SpendingPolicy};
///
/// # fn main() -> Result<(), sorocharge_signer::SorochargeError> {
/// // Pay at most 5 units (in 7-decimal base units) of one token, to one payee.
/// let usdc = parse_address("CAZTGMZTGMZTGMZTGMZTGMZTGMZTGMZTGMZTGMZTGMZTGMZTGMZTGGJH")?;
/// let payee = parse_address("GCQJVJPUPJTVTABP7FK7RXBNFIKKLSM5EO7JP6DECJ77SOBUKWSPB64N")?;
/// let policy = SpendingPolicy::deny_all()
///     .allow_asset(usdc, 50_000_000)
///     .allow_recipient(payee);
/// # let _ = policy;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpendingPolicy {
    /// `None` only for [`SpendingPolicy::permissive`]: any asset, any amount.
    /// Otherwise the allowed asset contracts (by strkey), each with its
    /// maximum per payment. Empty means nothing is allowed.
    assets: Option<BTreeMap<String, i128>>,
    /// `None`: any recipient. Otherwise only these recipients (by strkey).
    recipients: Option<BTreeSet<String>>,
}

/// The default refuses every payment; see [`SpendingPolicy::deny_all`].
///
/// Written out rather than derived: a derived `Default` would leave both
/// fields `None`, which is the *permissive* policy, the opposite of the
/// documented default.
impl Default for SpendingPolicy {
    fn default() -> Self {
        Self::deny_all()
    }
}

impl SpendingPolicy {
    /// A policy that allows no asset, so it refuses every payment until
    /// [`allow_asset`](Self::allow_asset) is called. This is the default.
    pub fn deny_all() -> Self {
        Self {
            assets: Some(BTreeMap::new()),
            recipients: None,
        }
    }

    /// A policy that allows any asset, any amount and any recipient: the
    /// client signs whatever the server's challenge asks for.
    ///
    /// Only use this when something outside this library already bounds what
    /// the signer can spend (for example, a signing key funded with only what
    /// it may lose). It is never the default, so choosing it is explicit.
    pub fn permissive() -> Self {
        Self {
            assets: None,
            recipients: None,
        }
    }

    /// Allows payments in `asset` (a token contract address) of at most
    /// `max_per_payment` base units each. Calling it again for the same asset
    /// replaces its maximum.
    ///
    /// On a [`permissive`](Self::permissive) policy this narrows it: only the
    /// assets allowed this way are accepted from then on. A maximum of zero
    /// or less allows the asset to be listed but refuses every amount, since
    /// every valid charge is positive.
    #[must_use]
    pub fn allow_asset(mut self, asset: Address, max_per_payment: i128) -> Self {
        self.assets
            .get_or_insert_with(BTreeMap::new)
            .insert(asset.to_string(), max_per_payment);
        self
    }

    /// Allows payments to `recipient`. Once any recipient is allowed, a
    /// payment to an address that was not allowed this way is refused.
    #[must_use]
    pub fn allow_recipient(mut self, recipient: Address) -> Self {
        self.recipients
            .get_or_insert_with(BTreeSet::new)
            .insert(recipient.to_string());
        self
    }

    /// Checks a resolved charge against this policy.
    ///
    /// Call it after the challenge's terms have been parsed into
    /// [`ChargeParams`] and before building or signing anything. The checks
    /// run in a fixed order, asset then amount then recipient, so the error
    /// names the first rule the charge breaks.
    ///
    /// # Errors
    ///
    /// - [`PolicyViolation::AssetNotAllowed`] if the asset is not allowed.
    /// - [`PolicyViolation::AmountOverLimit`] if the amount exceeds the
    ///   asset's maximum per payment.
    /// - [`PolicyViolation::RecipientNotAllowed`] if recipients are restricted
    ///   and this one is not allowed.
    pub fn check(&self, params: &ChargeParams) -> Result<(), PolicyViolation> {
        let asset = params.asset_contract.to_string();
        if let Some(allowed) = &self.assets {
            let Some(&max_per_payment) = allowed.get(&asset) else {
                return Err(PolicyViolation::AssetNotAllowed { asset });
            };
            if params.amount > max_per_payment {
                return Err(PolicyViolation::AmountOverLimit {
                    asset,
                    amount: params.amount,
                    max_per_payment,
                });
            }
        }
        if let Some(allowed) = &self.recipients {
            let recipient = params.recipient.to_string();
            if !allowed.contains(&recipient) {
                return Err(PolicyViolation::RecipientNotAllowed { recipient });
            }
        }
        Ok(())
    }
}

/// Which [`SpendingPolicy`] rule a charge broke. Returned before anything is
/// signed, so nothing has been sent when a caller sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PolicyViolation {
    /// The charge is in an asset contract the policy does not allow. Under
    /// the default policy this is every asset.
    AssetNotAllowed {
        /// The asset contract strkey the challenge named.
        asset: String,
    },
    /// The charge is in an allowed asset but for more than its maximum per
    /// payment.
    AmountOverLimit {
        /// The asset contract strkey the challenge named.
        asset: String,
        /// The amount the challenge asked for, in base units.
        amount: i128,
        /// The policy's maximum for this asset, in base units.
        max_per_payment: i128,
    },
    /// The policy restricts recipients and the charge pays someone else.
    RecipientNotAllowed {
        /// The recipient strkey the challenge named.
        recipient: String,
    },
}

impl fmt::Display for PolicyViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AssetNotAllowed { asset } => write!(
                f,
                "the spending policy does not allow payments in asset {asset}"
            ),
            Self::AmountOverLimit {
                asset,
                amount,
                max_per_payment,
            } => write!(
                f,
                "the spending policy allows at most {max_per_payment} base units of asset \
                 {asset} per payment, but {amount} was requested"
            ),
            Self::RecipientNotAllowed { recipient } => write!(
                f,
                "the spending policy does not allow payments to {recipient}"
            ),
        }
    }
}

impl std::error::Error for PolicyViolation {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::parse_address;

    const ASSET: &str = "CAZTGMZTGMZTGMZTGMZTGMZTGMZTGMZTGMZTGMZTGMZTGMZTGMZTGGJH";
    const OTHER_ASSET: &str = "CBIELTK6YBZJU5UP2WWQEUCYKLPU6AUNZ2BQ4WWFEIE3USCIHMXQDAMA";
    const PAYEE: &str = "GCQJVJPUPJTVTABP7FK7RXBNFIKKLSM5EO7JP6DECJ77SOBUKWSPB64N";
    const OTHER_PAYEE: &str = "GDIEVMRSOQV3JKZ2CNUL2RQV4TTNAISKW4NAC25PQUQKGMWJO6DTOAE7";

    fn addr(strkey: &str) -> Address {
        parse_address(strkey).expect("valid test strkey")
    }

    fn charge(asset: &str, amount: i128, recipient: &str) -> ChargeParams {
        ChargeParams {
            asset_contract: addr(asset),
            amount,
            payer: addr(OTHER_PAYEE),
            recipient: addr(recipient),
            valid_until_ledger: 100,
        }
    }

    #[test]
    fn the_default_policy_refuses_every_payment() {
        assert_eq!(SpendingPolicy::default(), SpendingPolicy::deny_all());
        assert_eq!(
            SpendingPolicy::default().check(&charge(ASSET, 1, PAYEE)),
            Err(PolicyViolation::AssetNotAllowed {
                asset: ASSET.to_string()
            })
        );
    }

    #[test]
    fn a_permissive_policy_allows_anything() {
        let policy = SpendingPolicy::permissive();
        assert_eq!(policy.check(&charge(ASSET, i128::MAX, PAYEE)), Ok(()));
        assert_eq!(policy.check(&charge(OTHER_ASSET, 1, OTHER_PAYEE)), Ok(()));
    }

    #[test]
    fn an_allowed_asset_is_paid_up_to_and_including_its_maximum() {
        let policy = SpendingPolicy::deny_all().allow_asset(addr(ASSET), 1_000);
        assert_eq!(policy.check(&charge(ASSET, 999, PAYEE)), Ok(()));
        assert_eq!(policy.check(&charge(ASSET, 1_000, PAYEE)), Ok(()));
        assert_eq!(
            policy.check(&charge(ASSET, 1_001, PAYEE)),
            Err(PolicyViolation::AmountOverLimit {
                asset: ASSET.to_string(),
                amount: 1_001,
                max_per_payment: 1_000,
            })
        );
    }

    #[test]
    fn an_unlisted_asset_is_refused() {
        let policy = SpendingPolicy::deny_all().allow_asset(addr(ASSET), 1_000);
        assert_eq!(
            policy.check(&charge(OTHER_ASSET, 1, PAYEE)),
            Err(PolicyViolation::AssetNotAllowed {
                asset: OTHER_ASSET.to_string()
            })
        );
    }

    #[test]
    fn an_unlisted_recipient_is_refused_once_recipients_are_restricted() {
        let open = SpendingPolicy::deny_all().allow_asset(addr(ASSET), 1_000);
        assert_eq!(open.check(&charge(ASSET, 1, OTHER_PAYEE)), Ok(()));

        let restricted = open.allow_recipient(addr(PAYEE));
        assert_eq!(restricted.check(&charge(ASSET, 1, PAYEE)), Ok(()));
        assert_eq!(
            restricted.check(&charge(ASSET, 1, OTHER_PAYEE)),
            Err(PolicyViolation::RecipientNotAllowed {
                recipient: OTHER_PAYEE.to_string()
            })
        );
    }

    #[test]
    fn allowing_an_asset_narrows_a_permissive_policy() {
        let policy = SpendingPolicy::permissive().allow_asset(addr(ASSET), 10);
        assert_eq!(policy.check(&charge(ASSET, 10, PAYEE)), Ok(()));
        assert!(matches!(
            policy.check(&charge(OTHER_ASSET, 1, PAYEE)),
            Err(PolicyViolation::AssetNotAllowed { .. })
        ));
    }

    #[test]
    fn a_non_positive_maximum_refuses_every_amount() {
        for max in [0, -1, i128::MIN] {
            let policy = SpendingPolicy::deny_all().allow_asset(addr(ASSET), max);
            assert!(matches!(
                policy.check(&charge(ASSET, 1, PAYEE)),
                Err(PolicyViolation::AmountOverLimit { .. })
            ));
        }
    }

    #[test]
    fn allowing_an_asset_again_replaces_its_maximum() {
        let policy = SpendingPolicy::deny_all()
            .allow_asset(addr(ASSET), 10)
            .allow_asset(addr(ASSET), 5);
        assert!(policy.check(&charge(ASSET, 6, PAYEE)).is_err());
        assert_eq!(policy.check(&charge(ASSET, 5, PAYEE)), Ok(()));
    }

    #[test]
    fn the_asset_rule_is_reported_before_the_recipient_rule() {
        let policy = SpendingPolicy::deny_all()
            .allow_asset(addr(ASSET), 10)
            .allow_recipient(addr(PAYEE));
        assert!(matches!(
            policy.check(&charge(OTHER_ASSET, 1, OTHER_PAYEE)),
            Err(PolicyViolation::AssetNotAllowed { .. })
        ));
        assert!(matches!(
            policy.check(&charge(ASSET, 11, OTHER_PAYEE)),
            Err(PolicyViolation::AmountOverLimit { .. })
        ));
    }

    #[test]
    fn violations_explain_themselves() {
        let text = PolicyViolation::AmountOverLimit {
            asset: ASSET.to_string(),
            amount: 11,
            max_per_payment: 10,
        }
        .to_string();
        assert!(
            text.contains("at most 10") && text.contains("11 was requested"),
            "{text}"
        );
    }
}
