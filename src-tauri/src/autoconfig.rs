//! Server settings discovery: built-in presets → Mozilla ISPDB → guess.

use std::sync::OnceLock;

use regex::Regex;

use crate::models::{AutoConfig, Security, ServerConfig};

struct Preset {
    domains: &'static [&'static str],
    imap: (&'static str, u16, Security),
    smtp: (&'static str, u16, Security),
    /// i18n key of a hint shown in the account dialog
    note: Option<&'static str>,
}

const PRESETS: &[Preset] = &[
    Preset {
        domains: &["gmail.com", "googlemail.com"],
        imap: ("imap.gmail.com", 993, Security::Ssl),
        smtp: ("smtp.gmail.com", 465, Security::Ssl),
        note: Some("hint.gmail"),
    },
    Preset {
        domains: &["ukr.net"],
        imap: ("imap.ukr.net", 993, Security::Ssl),
        smtp: ("smtp.ukr.net", 465, Security::Ssl),
        note: Some("hint.ukrnet"),
    },
    Preset {
        domains: &["outlook.com", "hotmail.com", "live.com", "msn.com"],
        imap: ("outlook.office365.com", 993, Security::Ssl),
        smtp: ("smtp-mail.outlook.com", 587, Security::Starttls),
        note: Some("hint.outlook"),
    },
    Preset {
        domains: &["yahoo.com", "ymail.com"],
        imap: ("imap.mail.yahoo.com", 993, Security::Ssl),
        smtp: ("smtp.mail.yahoo.com", 465, Security::Ssl),
        note: Some("hint.appPassword"),
    },
    Preset {
        domains: &["icloud.com", "me.com", "mac.com"],
        imap: ("imap.mail.me.com", 993, Security::Ssl),
        smtp: ("smtp.mail.me.com", 587, Security::Starttls),
        note: Some("hint.appPassword"),
    },
    Preset {
        domains: &["yandex.ru", "yandex.com", "yandex.ua", "ya.ru"],
        imap: ("imap.yandex.com", 993, Security::Ssl),
        smtp: ("smtp.yandex.com", 465, Security::Ssl),
        note: Some("hint.appPassword"),
    },
    Preset {
        domains: &["mail.ru", "inbox.ru", "list.ru", "bk.ru"],
        imap: ("imap.mail.ru", 993, Security::Ssl),
        smtp: ("smtp.mail.ru", 465, Security::Ssl),
        note: Some("hint.appPassword"),
    },
    Preset {
        domains: &["aol.com"],
        imap: ("imap.aol.com", 993, Security::Ssl),
        smtp: ("smtp.aol.com", 465, Security::Ssl),
        note: Some("hint.appPassword"),
    },
];

fn server(t: (&str, u16, Security), user: &str) -> ServerConfig {
    ServerConfig {
        host: t.0.into(),
        port: t.1,
        security: t.2,
        username: user.into(),
    }
}

pub async fn discover(email: &str) -> AutoConfig {
    let email = email.trim();
    let (local, domain) = email.rsplit_once('@').unwrap_or((email, ""));
    let domain = domain.to_ascii_lowercase();

    if let Some(p) = PRESETS
        .iter()
        .find(|p| p.domains.contains(&domain.as_str()))
    {
        return AutoConfig {
            imap: server(p.imap, email),
            smtp: server(p.smtp, email),
            source: "preset",
            note: p.note.map(str::to_string),
        };
    }

    if !domain.is_empty() {
        if let Some(cfg) = ispdb(&domain, email, local).await {
            return cfg;
        }
    }

    AutoConfig {
        imap: ServerConfig {
            host: format!("imap.{domain}"),
            port: 993,
            security: Security::Ssl,
            username: email.into(),
        },
        smtp: ServerConfig {
            host: format!("smtp.{domain}"),
            port: 465,
            security: Security::Ssl,
            username: email.into(),
        },
        source: "guess",
        note: None,
    }
}

fn tag<'a>(block: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&close)? + start;
    Some(block[start..end].trim())
}

fn parse_server(block: &str, email: &str, local: &str, domain: &str) -> Option<ServerConfig> {
    let host = tag(block, "hostname")?.to_string();
    let port = tag(block, "port")?.parse().ok()?;
    let security = match tag(block, "socketType")
        .unwrap_or("SSL")
        .to_ascii_uppercase()
        .as_str()
    {
        "STARTTLS" => Security::Starttls,
        "PLAIN" => Security::None,
        _ => Security::Ssl,
    };
    let username = tag(block, "username")
        .unwrap_or("%EMAILADDRESS%")
        .replace("%EMAILADDRESS%", email)
        .replace("%EMAILLOCALPART%", local)
        .replace("%EMAILDOMAIN%", domain);
    Some(ServerConfig {
        host,
        port,
        security,
        username,
    })
}

/// Thunderbird's public ISP database (only the domain is sent).
async fn ispdb(domain: &str, email: &str, local: &str) -> Option<AutoConfig> {
    static IMAP: OnceLock<Regex> = OnceLock::new();
    static SMTP: OnceLock<Regex> = OnceLock::new();
    let (status, body) =
        crate::net::https_get("autoconfig.thunderbird.net", &format!("/v1.1/{domain}"))
            .await
            .ok()?;
    if status != 200 {
        return None;
    }
    let imap_re = IMAP.get_or_init(|| {
        Regex::new(r#"(?s)<incomingServer type="imap">(.*?)</incomingServer>"#).unwrap()
    });
    let smtp_re = SMTP.get_or_init(|| {
        Regex::new(r#"(?s)<outgoingServer type="smtp">(.*?)</outgoingServer>"#).unwrap()
    });
    // Prefer encrypted entries when several are listed.
    let pick = |re: &Regex| -> Option<ServerConfig> {
        let all: Vec<ServerConfig> = re
            .captures_iter(&body)
            .filter_map(|c| parse_server(&c[1], email, local, domain))
            .collect();
        all.iter()
            .find(|s| s.security == Security::Ssl)
            .or_else(|| all.first())
            .cloned()
    };
    Some(AutoConfig {
        imap: pick(imap_re)?,
        smtp: pick(smtp_re)?,
        source: "ispdb",
        note: None,
    })
}
