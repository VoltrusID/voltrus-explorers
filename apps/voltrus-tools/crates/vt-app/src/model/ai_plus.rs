//! AI Plus, the per-seat AI add-on (chat in the app, PDF manuals read with
//! AI, the knowledge service). The console decides who has it (`ai_plus` in
//! `/api/connect/ai/status`); this sells it.
//!
//! - Store builds: the App Store subscriptions [`vt_store::AI_PLUS_MONTHLY`]
//!   and [`vt_store::AI_PLUS_YEARLY`] (their own subscription group, so they
//!   are held beside Pro), bought signed in with the account's
//!   `app_account_token`. The signed transaction is linked to the account,
//!   then the AI status is asked again. Restore Purchases covers them too.
//! - The direct download: the console's checkout in the browser, then
//!   "Check again".

use gpui::Context;
use vt_store::AI_PLUS_MONTHLY;

use super::AppModel;
use super::licence::{Busy, Sheet, off_thread};

/// The console's checkout page for `product` (signed in, per seat, card or
/// QRIS).
pub fn checkout_url(api_base: &str, product: &str) -> String {
    let key = if product == AI_PLUS_MONTHLY {
        "voltrusAiPlusMonthly"
    } else {
        "voltrusAiPlusYearly"
    };
    format!("{}/checkout/p/{key}", api_base.trim_end_matches('/'))
}

/// The App Store's display price per period ("$9.99/month"); `None` while
/// unknown.
pub fn per_period(price: Option<&String>, period: &str) -> Option<String> {
    price.map(|price| {
        if price.contains('/') {
            price.clone()
        } else {
            format!("{price}/{period}")
        }
    })
}

impl AppModel {
    /// Whether the console said this account has AI Plus.
    pub fn ai_plus_active(&self) -> bool {
        self.assistant
            .status
            .as_ref()
            .is_some_and(|status| status.ai_plus)
    }

    /// The AI Plus sheet, with the account's AI status asked again.
    pub fn see_ai_plus(&mut self, cx: &mut Context<Self>) {
        self.open_licence_sheet(Sheet::AiPlus, cx);
        self.refresh_assist_status(cx);
    }

    /// Buy AI Plus: through the App Store in store builds (signed in first:
    /// the purchase is bound to the account), the console's checkout
    /// elsewhere.
    pub fn buy_ai_plus(
        &mut self,
        product: &'static str,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self.licensing.busy.is_some() {
            return;
        }
        if !self.licensing.live() {
            self.licensing.notice = Some(("A preview: nothing is bought.".into(), false));
            cx.notify();
            return;
        }
        if !vt_store::store_build() {
            let url = checkout_url(&self.licensing.pro_config.api_base, product);
            cx.open_url(&url);
            let message = match self.licensing.user.as_ref().map(|user| user.email.as_str()) {
                Some(email) if !email.is_empty() => format!(
                    "Buy AI Plus in the Voltrus console with {email}, then choose Check again."
                ),
                Some(_) => "Buy AI Plus in the Voltrus console with this account, then choose \
                            Check again."
                    .to_owned(),
                None => "Buy AI Plus in the Voltrus console, then sign in here with the same \
                         account."
                    .to_owned(),
            };
            self.licensing.notice = Some((message.into(), false));
            cx.notify();
            return;
        }
        if self.licensing.user.is_none() {
            self.licensing.pending_purchase = Some(product);
            self.sign_in(window, cx);
            return;
        }
        self.purchase_subscription(product, cx);
    }

    /// After a verified App Store purchase of AI Plus: link the signed
    /// transaction to the account, then ask the console for AI Plus.
    pub(super) fn link_ai_plus(&mut self, transactions: Vec<String>, cx: &mut Context<Self>) {
        let Some(account) = self.licensing.signed_in_account() else {
            return;
        };
        self.licensing.busy = Some(Busy::Check);
        cx.notify();
        off_thread(
            cx,
            move || {
                let refusal = if transactions.is_empty() {
                    None
                } else {
                    account.link_transactions(&transactions).refusal
                };
                (refusal, account.assist_status())
            },
            |model, (refusal, status), cx| {
                model.licensing.busy = None;
                if let Ok(status) = status {
                    model.assistant.status = Some(status);
                }
                if model.ai_plus_active() {
                    model.close_ai_plus_sheet();
                    model.show_toast("AI Plus is on. Thank you!", false, cx);
                } else {
                    let message = refusal.unwrap_or_else(|| {
                        "The App Store subscription went through, but Voltrus could not confirm \
                         AI Plus yet. Try Check again in a moment."
                            .to_owned()
                    });
                    model.licensing.notice = Some((message.into(), true));
                }
                cx.notify();
            },
        );
    }

    /// "Check again" on the AI Plus sheet: ask the console now (after buying
    /// in the browser, or a link that didn't answer).
    pub fn check_ai_plus(&mut self, cx: &mut Context<Self>) {
        if self.licensing.busy.is_some() {
            return;
        }
        let Some(account) = self.licensing.signed_in_account() else {
            return;
        };
        self.licensing.busy = Some(Busy::Check);
        self.licensing.notice = None;
        cx.notify();
        off_thread(
            cx,
            move || account.assist_status(),
            |model, status, cx| {
                model.licensing.busy = None;
                match status {
                    Ok(status) => {
                        model.assistant.status = Some(status);
                        if model.ai_plus_active() {
                            model.close_ai_plus_sheet();
                            model.show_toast("AI Plus is active. Thank you!", false, cx);
                        } else {
                            model.licensing.notice = Some((
                                "No AI Plus on this account yet. It can take a minute after \
                                 paying."
                                    .into(),
                                false,
                            ));
                        }
                    }
                    Err(_) => {
                        model.licensing.notice = Some((
                            "Voltrus could not be reached. Check your internet connection.".into(),
                            true,
                        ));
                    }
                }
                cx.notify();
            },
        );
    }

    fn close_ai_plus_sheet(&mut self) {
        if self.licensing.sheet == Some(Sheet::AiPlus) {
            self.licensing.sheet = None;
            self.licensing.notice = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use vt_store::AI_PLUS_YEARLY;

    use super::*;

    #[test]
    fn the_direct_download_buys_in_the_console() {
        assert_eq!(
            checkout_url("https://console.voltrus.id/", AI_PLUS_MONTHLY),
            "https://console.voltrus.id/checkout/p/voltrusAiPlusMonthly"
        );
        assert_eq!(
            checkout_url("https://console.voltrus.id", AI_PLUS_YEARLY),
            "https://console.voltrus.id/checkout/p/voltrusAiPlusYearly"
        );
    }

    #[test]
    fn prices_read_per_period() {
        assert_eq!(
            per_period(Some(&"$9.99".to_owned()), "month").as_deref(),
            Some("$9.99/month")
        );
        assert_eq!(per_period(None, "year"), None);
    }
}
