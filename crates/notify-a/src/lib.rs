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
