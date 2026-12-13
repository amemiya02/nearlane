//! Shared Bilingual Fluent Localization Runtime (`en` & `zh-Hans`) (§10.6).
//!
//! Embeds `i18n/shared/en.ftl` and `i18n/shared/zh-Hans.ftl` directly so CLI, Linux GTK4,
//! and Web Portal render consistent localized prose from stable keys + structured params.

use fluent_bundle::{FluentArgs, FluentBundle, FluentResource, FluentValue};
use unic_langid::LanguageIdentifier;

const EN_FTL: &str = include_str!("../../../i18n/shared/en.ftl");
const ZH_HANS_FTL: &str = include_str!("../../../i18n/shared/zh-Hans.ftl");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locale {
    En,
    ZhHans,
}

impl Locale {
    /// Resolve any BCP-47 / POSIX locale tag: all `zh-*` map to `zh-Hans`; everything else falls back to `en` (§10.6).
    pub fn resolve(tag: &str) -> Self {
        let lower = tag.trim().to_ascii_lowercase();
        if lower.starts_with("zh") {
            Locale::ZhHans
        } else {
            Locale::En
        }
    }

    /// Detect locale from CLI override -> `NEARLANE_LANG` -> `LC_MESSAGES` -> `LANG` (§10.6).
    pub fn detect(cli_override: Option<&str>) -> Self {
        if let Some(ov) = cli_override {
            return Self::resolve(ov);
        }
        for var in ["NEARLANE_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(var) {
                if !val.is_empty() && val != "C" && val != "POSIX" {
                    return Self::resolve(&val);
                }
            }
        }
        Locale::En
    }

    pub fn code(self) -> &'static str {
        match self {
            Locale::En => "en",
            Locale::ZhHans => "zh-Hans",
        }
    }
}

pub struct Localizer {
    locale: Locale,
    primary: FluentBundle<FluentResource>,
    fallback: FluentBundle<FluentResource>,
}

impl Localizer {
    pub fn new(locale: Locale) -> Self {
        let primary = build_bundle(locale);
        let fallback = build_bundle(Locale::En);
        Self {
            locale,
            primary,
            fallback,
        }
    }

    pub fn locale(&self) -> Locale {
        self.locale
    }

    /// Render a Fluent key with optional string or integer arguments.
    pub fn tr(&self, key: &str, args: &[(&str, FluentValue<'_>)]) -> String {
        let mut fargs = FluentArgs::new();
        for (k, v) in args {
            fargs.set(*k, v.clone());
        }
        if let Some(rendered) = format_in_bundle(&self.primary, key, &fargs) {
            return rendered;
        }
        if let Some(rendered) = format_in_bundle(&self.fallback, key, &fargs) {
            return rendered;
        }
        key.to_string()
    }
}

fn build_bundle(locale: Locale) -> FluentBundle<FluentResource> {
    let (id_str, src) = match locale {
        Locale::En => ("en", EN_FTL),
        Locale::ZhHans => ("zh-Hans", ZH_HANS_FTL),
    };
    let langid: LanguageIdentifier = id_str.parse().expect("valid langid");
    let mut bundle = FluentBundle::new(vec![langid]);
    // Disable bidi isolation marks in plain terminal output while keeping values clean
    bundle.set_use_isolating(false);
    let res = FluentResource::try_new(src.to_string()).expect("embedded FTL valid");
    bundle.add_resource(res).expect("add FTL resource");
    bundle
}

fn format_in_bundle(
    bundle: &FluentBundle<FluentResource>,
    key: &str,
    args: &FluentArgs<'_>,
) -> Option<String> {
    let msg = bundle.get_message(key)?;
    let pattern = msg.value()?;
    let mut errors = Vec::new();
    let val = bundle.format_pattern(pattern, Some(args), &mut errors);
    Some(val.into_owned())
}

/// Format capacity using binary prefixes (KiB / MiB / GiB) per §0.3.
pub fn format_binary_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.2} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilingual_rendering_and_plurals() {
        let en = Localizer::new(Locale::En);
        let zh = Localizer::new(Locale::ZhHans);

        assert_eq!(en.tr("mode-fleet", &[]), "My Fleet");
        assert_eq!(zh.tr("mode-fleet", &[]), "自有设备");

        let one_en = en.tr(
            "transfer-progress-summary",
            &[
                ("count", FluentValue::from(1)),
                ("bytes", FluentValue::from("4.0 MiB")),
                ("peer", FluentValue::from("iPhone")),
            ],
        );
        assert!(one_en.contains("1 item"));

        let many_zh = zh.tr(
            "transfer-progress-summary",
            &[
                ("count", FluentValue::from(5)),
                ("bytes", FluentValue::from("20.0 MiB")),
                ("peer", FluentValue::from("iPhone")),
            ],
        );
        assert!(many_zh.contains("5 个项目"));
    }
}
