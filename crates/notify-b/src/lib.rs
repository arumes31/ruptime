//! Notification providers. OWNER: notify-b agent. Keep `all()` listing every provider.
use std::sync::Arc;

use ruptime_plugin::Notifier;

mod dkim;
pub mod mail;
pub mod openwa;
pub mod opsgenie;
pub mod opsimate;
pub mod pagerduty;
pub mod pagertree;
pub mod pinglet;
pub mod plivo;
pub mod promosms;
pub mod pumble;
pub mod pushbullet;
pub mod pushdeer;
pub mod pushover;
pub mod pushplus;
pub mod pushy;
pub mod resend;
pub mod rocket_chat;
pub mod send_grid;
pub mod serverchan;
pub mod serwersms;
pub mod sevenio;
pub mod signal;
pub mod signalgrid;
pub mod signl4;
pub mod slack;
pub mod sms_gateway;
pub mod sms_planet;
pub mod smsc;
pub mod smseagle;
pub mod smsir;
pub mod smsmanager;
pub mod smspartner;
pub mod smtp;
pub mod splunk;
pub mod spugpush;
pub mod squadcast;
pub mod stackfield;
pub mod teams;
pub mod techulus_push;
pub mod telegram;
pub mod telnyx;
pub mod teltonika;
pub mod threema;
pub mod trigv;
pub mod turbosmtp;
pub mod twilio;
pub mod vk;
pub mod vkteams;
pub mod waha;
pub mod webhook;
pub mod webpush;
pub mod wecom;
pub mod whapi;
pub mod wpush;
pub mod wxpusher;
pub mod yzj;
pub mod zoho_cliq;

#[cfg(test)]
mod testutil;
mod util;

pub fn all() -> Vec<Arc<dyn Notifier>> {
    vec![
        Arc::new(openwa::Openwa),
        Arc::new(opsgenie::Opsgenie),
        Arc::new(opsimate::Opsimate),
        Arc::new(pagerduty::Pagerduty),
        Arc::new(pagertree::Pagertree),
        Arc::new(pinglet::Pinglet),
        Arc::new(plivo::Plivo),
        Arc::new(promosms::Promosms),
        Arc::new(pumble::Pumble),
        Arc::new(pushbullet::Pushbullet),
        Arc::new(pushdeer::Pushdeer),
        Arc::new(pushover::Pushover),
        Arc::new(pushplus::Pushplus),
        Arc::new(pushy::Pushy),
        Arc::new(resend::Resend),
        Arc::new(rocket_chat::RocketChat),
        Arc::new(send_grid::SendGrid),
        Arc::new(serverchan::Serverchan),
        Arc::new(serwersms::Serwersms),
        Arc::new(sevenio::Sevenio),
        Arc::new(signal::Signal),
        Arc::new(signalgrid::Signalgrid),
        Arc::new(signl4::Signl4),
        Arc::new(slack::Slack),
        Arc::new(sms_gateway::SmsGateway),
        Arc::new(sms_planet::SmsPlanet),
        Arc::new(smsc::Smsc),
        Arc::new(smseagle::Smseagle),
        Arc::new(smsir::Smsir),
        Arc::new(smsmanager::Smsmanager),
        Arc::new(smspartner::Smspartner),
        Arc::new(smtp::Smtp),
        Arc::new(splunk::Splunk),
        Arc::new(spugpush::Spugpush),
        Arc::new(squadcast::Squadcast),
        Arc::new(stackfield::Stackfield),
        Arc::new(teams::Teams),
        Arc::new(techulus_push::TechulusPush),
        Arc::new(telegram::Telegram),
        Arc::new(telnyx::Telnyx),
        Arc::new(teltonika::Teltonika),
        Arc::new(threema::Threema),
        Arc::new(trigv::Trigv),
        Arc::new(turbosmtp::Turbosmtp),
        Arc::new(twilio::Twilio),
        Arc::new(vk::Vk),
        Arc::new(vkteams::Vkteams),
        Arc::new(waha::Waha),
        Arc::new(webhook::Webhook),
        Arc::new(webpush::Webpush),
        Arc::new(wecom::Wecom),
        Arc::new(whapi::Whapi),
        Arc::new(wpush::Wpush),
        Arc::new(wxpusher::Wxpusher),
        Arc::new(yzj::Yzj),
        Arc::new(zoho_cliq::ZohoCliq),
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
                for c in f.show_when.iter().chain(&f.and_when) {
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
        use ruptime_plugin::ruptime_core::FieldKind;
        let cond = |p: &str, k: &str| field(p, k).show_when.map(|c| (c.key, c.values));
        // the content type is only asked (and required) for POST
        assert_eq!(
            cond("webhook", "webhookContentType"),
            Some(("httpMethod".into(), vec!["post".to_string(), String::new()]))
        );
        // the custom body only for POST with the custom content type (upstream nests the two v-ifs)
        let body = field("webhook", "webhookCustomBody");
        assert_eq!(
            cond("webhook", "webhookCustomBody"),
            Some(("httpMethod".into(), vec!["post".to_string(), String::new()]))
        );
        assert_eq!(
            body.and_when
                .iter()
                .map(|c| (c.key.as_str(), c.values.clone()))
                .collect::<Vec<_>>(),
            vec![("webhookContentType", vec!["custom".to_string()])]
        );
        assert_eq!(
            cond("telegram", "telegramTemplate"),
            Some(("telegramUseTemplate".into(), vec!["true".to_string()]))
        );
        assert!(cond("SMSEagle", "smseagleRecipientTo").is_some());
        // SMSEagle's two-key v-ifs: (config, shown keys among priority/msgType/duration), each at most once
        let eagle = super::all().into_iter().find(|p| p.id() == "SMSEagle");
        let eagle = eagle.map(|p| p.fields()).unwrap_or_default();
        let shown = |cfg: &[(&str, &str)]| -> Vec<String> {
            let val = |k: &str| cfg.iter().find(|(c, _)| *c == k).map_or("", |(_, v)| *v);
            let holds = |c: &ruptime_plugin::ruptime_core::FieldCond| {
                c.values.iter().any(|v| v == val(&c.key))
            };
            eagle
                .iter()
                .filter(|f| {
                    ["smseaglePriority", "smseagleMsgType", "smseagleDuration"]
                        .contains(&f.key.as_str())
                })
                .filter(|f| f.show_when.iter().chain(&f.and_when).all(holds))
                .map(|f| f.key.clone())
                .collect()
        };
        let v1 = ("smseagleApiType", "smseagle-apiv1");
        assert_eq!(
            shown(&[
                v1,
                ("smseagleRecipientType", "smseagle-to"),
                ("smseagleMsgType", "smseagle-sms")
            ]),
            ["smseaglePriority", "smseagleMsgType"]
        );
        assert_eq!(
            shown(&[
                v1,
                ("smseagleRecipientType", "smseagle-to"),
                ("smseagleMsgType", "smseagle-ring")
            ]),
            ["smseagleMsgType", "smseagleDuration"]
        );
        assert_eq!(
            shown(&[
                v1,
                ("smseagleRecipientType", "smseagle-group"),
                ("smseagleMsgType", "smseagle-ring")
            ]),
            ["smseaglePriority"]
        );
        assert_eq!(
            shown(&[
                v1,
                ("smseagleRecipientType", "smseagle-group"),
                ("smseagleMsgType", "smseagle-sms")
            ]),
            ["smseaglePriority"]
        );
        assert_eq!(
            shown(&[
                ("smseagleApiType", "smseagle-apiv2"),
                ("smseagleMsgType", "smseagle-tts")
            ]),
            ["smseaglePriority", "smseagleMsgType", "smseagleDuration"]
        );
        assert_eq!(field("Splunk", "splunkRestURL").kind, FieldKind::Password);
    }
}
