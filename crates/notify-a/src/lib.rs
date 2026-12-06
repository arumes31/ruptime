//! Notification providers. OWNER: notify-a agent. Keep `all()` listing every provider.
use std::sync::Arc;

use ruptime_plugin::Notifier;

pub mod alerta;
pub mod alertnow;
pub mod aliyun_sms;
pub mod amootsms;
pub mod apprise;
pub mod bale;
pub mod bark;
pub mod bearsms;
pub mod bitrix24;
pub mod brevo;
pub mod call_me_bot;
pub mod cellsynt;
pub mod clicksendsms;
pub mod clickup;
pub mod dingding;
pub mod discord;
pub mod egosms;
pub mod evolution;
pub mod feishu;
pub mod flashduty;
pub mod flowtriq;
pub mod fluxer;
pub mod freemobile;
pub mod goalert;
pub mod google_chat;
pub mod google_sheets;
pub mod gorush;
pub mod gotify;
pub mod grafana_oncall;
pub mod gtx_messaging;
pub mod halopsa;
pub mod heii_oncall;
pub mod home_assistant;
pub mod indigo;
pub mod jira_service_management;
pub mod keep;
pub mod kook;
pub mod kwtsms;
pub mod line;
pub mod lunasea;
pub mod matrix;
pub mod mattermost;
pub mod max;
pub mod microsoft_graph;
pub mod milky;
pub mod nextcloudtalk;
pub mod nostr;
pub mod notifery;
pub mod notifyapp;
pub mod ntfy;
pub mod octopush;
pub mod onebot;
pub mod onechat;
pub mod onesender;
pub mod ooredoo;
pub mod p360messenger;
pub mod p46elks;
#[cfg(test)]
mod test_util;

pub fn all() -> Vec<Arc<dyn Notifier>> {
    vec![
        Arc::new(p360messenger::P360messenger),
        Arc::new(p46elks::P46elks),
        Arc::new(alerta::Alerta),
        Arc::new(alertnow::Alertnow),
        Arc::new(aliyun_sms::AliyunSms),
        Arc::new(amootsms::Amootsms),
        Arc::new(apprise::Apprise),
        Arc::new(bale::Bale),
        Arc::new(bark::Bark),
        Arc::new(bearsms::Bearsms),
        Arc::new(bitrix24::Bitrix24),
        Arc::new(brevo::Brevo),
        Arc::new(call_me_bot::CallMeBot),
        Arc::new(cellsynt::Cellsynt),
        Arc::new(clicksendsms::Clicksendsms),
        Arc::new(clickup::Clickup),
        Arc::new(dingding::Dingding),
        Arc::new(discord::Discord),
        Arc::new(egosms::Egosms),
        Arc::new(evolution::Evolution),
        Arc::new(feishu::Feishu),
        Arc::new(flashduty::Flashduty),
        Arc::new(flowtriq::Flowtriq),
        Arc::new(fluxer::Fluxer),
        Arc::new(freemobile::Freemobile),
        Arc::new(goalert::Goalert),
        Arc::new(google_chat::GoogleChat),
        Arc::new(google_sheets::GoogleSheets),
        Arc::new(gorush::Gorush),
        Arc::new(gotify::Gotify),
        Arc::new(grafana_oncall::GrafanaOncall),
        Arc::new(gtx_messaging::GtxMessaging),
        Arc::new(halopsa::HaloPSA),
        Arc::new(heii_oncall::HeiiOnCall),
        Arc::new(home_assistant::HomeAssistant),
        Arc::new(indigo::Indigo),
        Arc::new(jira_service_management::JiraServiceManagement),
        Arc::new(keep::Keep),
        Arc::new(kook::Kook),
        Arc::new(kwtsms::Kwtsms),
        Arc::new(line::Line),
        Arc::new(lunasea::Lunasea),
        Arc::new(matrix::Matrix),
        Arc::new(mattermost::Mattermost),
        Arc::new(max::Max),
        Arc::new(microsoft_graph::MicrosoftGraph),
        Arc::new(milky::Milky),
        Arc::new(nextcloudtalk::Nextcloudtalk),
        Arc::new(nostr::Nostr),
        Arc::new(notifery::Notifery),
        Arc::new(notifyapp::Notifyapp),
        Arc::new(ntfy::Ntfy),
        Arc::new(octopush::Octopush),
        Arc::new(onebot::Onebot),
        Arc::new(onechat::Onechat),
        Arc::new(onesender::Onesender),
        Arc::new(ooredoo::Ooredoo),
    ]
}

#[cfg(test)]
mod field_tests {
    /// Every `show_when` names another field of the same provider, so no field can be hidden for good.
    #[test]
    fn show_when_keys_exist() {
        for p in super::all() {
            let fields = p.fields();
            for f in &fields {
                if let Some(c) = &f.show_when {
                    assert!(
                        fields.iter().any(|o| o.key == c.key && o.key != f.key),
                        "{}: {} depends on unknown field {}",
                        p.id(),
                        f.key,
                        c.key
                    );
                    assert!(!c.values.is_empty(), "{}: {}", p.id(), f.key);
                }
            }
        }
    }

    fn field(provider: &str, key: &str) -> ruptime_plugin::ruptime_core::Field {
        let p = super::all().into_iter().find(|p| p.id() == provider);
        let f = p.and_then(|p| p.fields().into_iter().find(|f| f.key == key));
        f.unwrap_or_else(|| panic!("{provider}.{key} missing"))
    }

    #[test]
    fn conditional_fields_match_upstream_forms() {
        let cond = |p: &str, k: &str| field(p, k).show_when.map(|c| (c.key, c.values));
        assert_eq!(
            cond("discord", "threadId"),
            Some((
                "discordChannelType".into(),
                vec!["postToThread".to_string()]
            ))
        );
        assert_eq!(
            cond("amootsms", "amootPatternCodeId"),
            Some(("amootUsePattern".into(), vec!["true".to_string()]))
        );
        assert!(field("GoogleChat", "googleChatTemplate").required);
        assert!(cond("Whatsapp360messenger", "Whatsapp360messengerGroupIds").is_some());
        assert!(!field("FlashDuty", "flashdutyIntegrationKey").required);
    }
}
