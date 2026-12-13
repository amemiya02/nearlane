use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use fluent_syntax::ast::{Entry, Expression, InlineExpression, Pattern, PatternElement, VariantKey};
use fluent_syntax::parser;

#[derive(Parser)]
#[command(name = "xtask", about = "Nearlane workspace automation tasks")]
struct Cli {
    #[command(subcommand)]
    cmd: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Validate and export shared Fluent catalogs to Apple, Android, and Windows formats
    I18n {
        #[command(subcommand)]
        action: I18nAction,
    },
}

#[derive(Subcommand)]
enum I18nAction {
    /// Validate key parity, placeholder parity, allowed subset, and export drift
    Check,
    /// Export shared Fluent catalogs to .xcstrings, strings.xml, and .resw
    Export,
    /// Generate pseudo-localized catalog (en-XA) for truncation & hardcoded-string audits
    Pseudo {
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MessageValue {
    Simple(Vec<Segment>),
    Plural {
        var: String,
        one: Vec<Segment>,
        other: Vec<Segment>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Text(String),
    Var(String),
}

impl MessageValue {
    fn placeholders(&self) -> BTreeSet<String> {
        let mut set = BTreeSet::new();
        match self {
            MessageValue::Simple(segs) => collect_vars(segs, &mut set),
            MessageValue::Plural { var, one, other } => {
                set.insert(var.clone());
                collect_vars(one, &mut set);
                collect_vars(other, &mut set);
            }
        }
        set
    }

    fn is_plural(&self) -> bool {
        matches!(self, MessageValue::Plural { .. })
    }
}

fn collect_vars(segs: &[Segment], out: &mut BTreeSet<String>) {
    for s in segs {
        if let Segment::Var(v) = s {
            out.insert(v.clone());
        }
    }
}

fn workspace_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .expect("xtask lives under workspace root")
        .to_path_buf()
}

fn parse_ftl_subset(path: &Path) -> Result<BTreeMap<String, MessageValue>> {
    let src = fs::read_to_string(path)
        .with_context(|| format!("reading Fluent catalog {}", path.display()))?;
    let resource = parser::parse(src.as_str())
        .map_err(|(_, errs)| anyhow::anyhow!("Fluent parse errors in {}: {:?}", path.display(), errs))?;

    let mut map = BTreeMap::new();
    for entry in resource.body {
        match entry {
            Entry::Message(msg) => {
                if !msg.attributes.is_empty() {
                    bail!(
                        "{}: message '{}' uses Fluent attributes, which are disallowed in i18n/shared subset (§10.6)",
                        path.display(),
                        msg.id.name
                    );
                }
                let pattern = msg.value.ok_or_else(|| {
                    anyhow::anyhow!("{}: message '{}' has empty value", path.display(), msg.id.name)
                })?;
                let parsed = parse_pattern(&pattern, path, msg.id.name)?;
                if map.insert(msg.id.name.to_string(), parsed).is_some() {
                    bail!("{}: duplicate key '{}'", path.display(), msg.id.name);
                }
            }
            Entry::Comment(_) | Entry::GroupComment(_) | Entry::ResourceComment(_) => {}
            other => {
                bail!(
                    "{}: unsupported Fluent construct in shared subset: {:?}",
                    path.display(),
                    other
                );
            }
        }
    }
    Ok(map)
}

fn parse_pattern(pattern: &Pattern<&str>, path: &Path, key: &str) -> Result<MessageValue> {
    if pattern.elements.len() == 1 {
        if let PatternElement::Placeable {
            expression:
                Expression::Select {
                    selector: InlineExpression::VariableReference { id },
                    variants,
                },
        } = &pattern.elements[0]
        {
            let mut one = None;
            let mut other = None;
            for v in variants {
                let segs = parse_simple_segments(&v.value, path, key)?;
                match &v.key {
                    VariantKey::Identifier { name } if *name == "one" => one = Some(segs),
                    VariantKey::Identifier { name } if *name == "other" => other = Some(segs),
                    other_key => {
                        bail!(
                            "{}: message '{}' uses unsupported plural variant {:?} (only one/other allowed)",
                            path.display(),
                            key,
                            other_key
                        );
                    }
                }
            }
            let one = one.ok_or_else(|| {
                anyhow::anyhow!("{}: plural message '{}' missing [one] variant", path.display(), key)
            })?;
            let other = other.ok_or_else(|| {
                anyhow::anyhow!(
                    "{}: plural message '{}' missing *[other] variant",
                    path.display(),
                    key
                )
            })?;
            return Ok(MessageValue::Plural {
                var: id.name.to_string(),
                one,
                other,
            });
        }
    }

    let segs = parse_simple_segments(pattern, path, key)?;
    Ok(MessageValue::Simple(segs))
}

fn parse_simple_segments(pattern: &Pattern<&str>, path: &Path, key: &str) -> Result<Vec<Segment>> {
    let mut out = Vec::new();
    for el in &pattern.elements {
        match el {
            PatternElement::TextElement { value } => out.push(Segment::Text((*value).to_string())),
            PatternElement::Placeable {
                expression: Expression::Inline(InlineExpression::VariableReference { id }),
            } => out.push(Segment::Var(id.name.to_string())),
            other => {
                bail!(
                    "{}: message '{}' uses disallowed Fluent expression {:?} in shared subset (§10.6)",
                    path.display(),
                    key,
                    other
                );
            }
        }
    }
    Ok(out)
}

fn validate_parity(
    en: &BTreeMap<String, MessageValue>,
    zh: &BTreeMap<String, MessageValue>,
) -> Result<()> {
    let en_keys: BTreeSet<_> = en.keys().cloned().collect();
    let zh_keys: BTreeSet<_> = zh.keys().cloned().collect();

    let missing_in_zh: Vec<_> = en_keys.difference(&zh_keys).cloned().collect();
    let extra_in_zh: Vec<_> = zh_keys.difference(&en_keys).cloned().collect();
    if !missing_in_zh.is_empty() || !extra_in_zh.is_empty() {
        bail!(
            "i18n key mismatch! missing in zh-Hans: {:?}, extra in zh-Hans: {:?}",
            missing_in_zh,
            extra_in_zh
        );
    }

    for (key, en_val) in en {
        let zh_val = &zh[key];
        if en_val.is_plural() != zh_val.is_plural() {
            bail!("i18n plural mismatch on key '{}'", key);
        }
        let en_vars = en_val.placeholders();
        let zh_vars = zh_val.placeholders();
        if en_vars != zh_vars {
            bail!(
                "i18n placeholder mismatch on key '{}': en={:?}, zh-Hans={:?}",
                key,
                en_vars,
                zh_vars
            );
        }
    }
    Ok(())
}

fn render_apple_pattern(segs: &[Segment], var_order: &[String], plural_var: Option<&str>) -> String {
    let mut out = String::new();
    for s in segs {
        match s {
            Segment::Text(t) => out.push_str(&t.replace('%', "%%")),
            Segment::Var(v) => {
                let idx = var_order.iter().position(|x| x == v).unwrap() + 1;
                if plural_var == Some(v.as_str()) {
                    out.push_str(&format!("%{idx}$lld"));
                } else {
                    out.push_str(&format!("%{idx}$@"));
                }
            }
        }
    }
    out
}

fn build_xcstrings(
    en: &BTreeMap<String, MessageValue>,
    zh: &BTreeMap<String, MessageValue>,
) -> Result<String> {
    let mut strings_obj = serde_json::Map::new();
    for (key, en_val) in en {
        let zh_val = &zh[key];
        let vars: Vec<String> = en_val.placeholders().into_iter().collect();
        let mut localizations = serde_json::Map::new();

        for (lang, val) in [("en", en_val), ("zh-Hans", zh_val)] {
            let loc = match val {
                MessageValue::Simple(segs) => serde_json::json!({
                    "stringUnit": {
                        "state": "translated",
                        "value": render_apple_pattern(segs, &vars, None)
                    }
                }),
                MessageValue::Plural { var, one, other } => serde_json::json!({
                    "variations": {
                        "plural": {
                            "one": {
                                "stringUnit": {
                                    "state": "translated",
                                    "value": render_apple_pattern(one, &vars, Some(var))
                                }
                            },
                            "other": {
                                "stringUnit": {
                                    "state": "translated",
                                    "value": render_apple_pattern(other, &vars, Some(var))
                                }
                            }
                        }
                    }
                }),
            };
            localizations.insert(lang.to_string(), loc);
        }

        strings_obj.insert(
            key.clone(),
            serde_json::json!({
                "extractionState": "manual",
                "localizations": localizations
            }),
        );
    }

    let root = serde_json::json!({
        "sourceLanguage": "en",
        "strings": strings_obj,
        "version": "1.0"
    });
    Ok(serde_json::to_string_pretty(&root)? + "\n")
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "\\'")
}

fn render_android_pattern(segs: &[Segment], var_order: &[String], plural_var: Option<&str>) -> String {
    let mut out = String::new();
    for s in segs {
        match s {
            Segment::Text(t) => out.push_str(&xml_escape(&t.replace('%', "%%"))),
            Segment::Var(v) => {
                let idx = var_order.iter().position(|x| x == v).unwrap() + 1;
                if plural_var == Some(v.as_str()) {
                    out.push_str(&format!("%{idx}$d"));
                } else {
                    out.push_str(&format!("%{idx}$s"));
                }
            }
        }
    }
    out
}

fn build_android_xml(catalog: &BTreeMap<String, MessageValue>) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!-- AUTO-GENERATED by `cargo xtask i18n export`. Do not edit manually. -->\n<resources>\n",
    );
    for (key, val) in catalog {
        let android_key = key.replace('-', "_");
        let vars: Vec<String> = val.placeholders().into_iter().collect();
        match val {
            MessageValue::Simple(segs) => {
                let rendered = render_android_pattern(segs, &vars, None);
                out.push_str(&format!("    <string name=\"{android_key}\">{rendered}</string>\n"));
            }
            MessageValue::Plural { var, one, other } => {
                let r_one = render_android_pattern(one, &vars, Some(var));
                let r_other = render_android_pattern(other, &vars, Some(var));
                out.push_str(&format!("    <plurals name=\"{android_key}\">\n"));
                out.push_str(&format!("        <item quantity=\"one\">{r_one}</item>\n"));
                out.push_str(&format!("        <item quantity=\"other\">{r_other}</item>\n"));
                out.push_str("    </plurals>\n");
            }
        }
    }
    out.push_str("</resources>\n");
    out
}

fn resw_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn render_resw_pattern(segs: &[Segment]) -> String {
    let mut out = String::new();
    for s in segs {
        match s {
            Segment::Text(t) => out.push_str(&resw_escape(t)),
            Segment::Var(v) => out.push_str(&format!("{{{v}}}")),
        }
    }
    out
}

fn build_windows_resw(catalog: &BTreeMap<String, MessageValue>) -> String {
    let mut out = String::from(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!-- AUTO-GENERATED by `cargo xtask i18n export`. Do not edit manually. -->
<root>
  <resheader name="resmimetype">
    <value>text/microsoft-resx</value>
  </resheader>
  <resheader name="version">
    <value>2.0</value>
  </resheader>
  <resheader name="reader">
    <value>System.Resources.ResXResourceReader, System.Windows.Forms, Version=4.0.0.0, Culture=neutral, PublicKeyToken=b77a5c561934e089</value>
  </resheader>
  <resheader name="writer">
    <value>System.Resources.ResXResourceWriter, System.Windows.Forms, Version=4.0.0.0, Culture=neutral, PublicKeyToken=b77a5c561934e089</value>
  </resheader>
"#,
    );
    for (key, val) in catalog {
        let res_key = key.replace('-', "_");
        match val {
            MessageValue::Simple(segs) => {
                let value = render_resw_pattern(segs);
                out.push_str(&format!(
                    "  <data name=\"{res_key}\" xml:space=\"preserve\">\n    <value>{value}</value>\n  </data>\n"
                ));
            }
            MessageValue::Plural { one, other, .. } => {
                let v_one = render_resw_pattern(one);
                let v_other = render_resw_pattern(other);
                out.push_str(&format!(
                    "  <data name=\"{res_key}_one\" xml:space=\"preserve\">\n    <value>{v_one}</value>\n  </data>\n"
                ));
                out.push_str(&format!(
                    "  <data name=\"{res_key}_other\" xml:space=\"preserve\">\n    <value>{v_other}</value>\n  </data>\n"
                ));
            }
        }
    }
    out.push_str("</root>\n");
    out
}

fn pseudo_transform_text(s: &str) -> String {
    let mapped: String = s
        .chars()
        .map(|c| match c {
            'a' => 'à',
            'e' => 'é',
            'i' => 'î',
            'o' => 'ö',
            'u' => 'ü',
            'A' => 'À',
            'E' => 'É',
            'I' => 'Î',
            'O' => 'Ö',
            'U' => 'Ü',
            other => other,
        })
        .collect();
    // Expand string by ~30% to catch fixed-width UI truncation (§10.6)
    format!("[!! {mapped} ~~~ !!]")
}

fn render_pseudo_segs(segs: &[Segment]) -> String {
    let mut out = String::new();
    for s in segs {
        match s {
            Segment::Text(t) => out.push_str(&pseudo_transform_text(t)),
            Segment::Var(v) => out.push_str(&format!("{{ ${v} }}")),
        }
    }
    out
}

fn build_pseudo_ftl(en: &BTreeMap<String, MessageValue>) -> String {
    let mut out = String::from("# AUTO-GENERATED pseudo-localized catalog (en-XA)\n\n");
    for (key, val) in en {
        match val {
            MessageValue::Simple(segs) => {
                out.push_str(&format!("{key} = {}\n", render_pseudo_segs(segs)));
            }
            MessageValue::Plural { var, one, other } => {
                out.push_str(&format!(
                    "{key} = {{ ${var} ->\n    [one] {}\n   *[other] {}\n}}\n",
                    render_pseudo_segs(one),
                    render_pseudo_segs(other)
                ));
            }
        }
    }
    out
}

fn export_targets(root: &Path) -> Vec<(PathBuf, String)> {
    let en = parse_ftl_subset(&root.join("i18n/shared/en.ftl")).expect("en.ftl valid");
    let zh = parse_ftl_subset(&root.join("i18n/shared/zh-Hans.ftl")).expect("zh-Hans.ftl valid");
    validate_parity(&en, &zh).expect("parity valid");

    let xcstrings = build_xcstrings(&en, &zh).expect("xcstrings build");
    let android_en = build_android_xml(&en);
    let android_zh = build_android_xml(&zh);
    let win_en = build_windows_resw(&en);
    let win_zh = build_windows_resw(&zh);

    vec![
        (root.join("platforms/macos/Shared/Localizable.xcstrings"), xcstrings.clone()),
        (root.join("platforms/ios/Shared/Localizable.xcstrings"), xcstrings),
        (root.join("platforms/android/app/src/main/res/values/strings.xml"), android_en),
        (root.join("platforms/android/app/src/main/res/values-zh-rCN/strings.xml"), android_zh),
        (root.join("platforms/windows/Nearlane.App/Strings/en-US/Resources.resw"), win_en),
        (root.join("platforms/windows/Nearlane.App/Strings/zh-CN/Resources.resw"), win_zh),
    ]
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = workspace_root();

    match cli.cmd {
        Command::I18n { action } => {
            let en = parse_ftl_subset(&root.join("i18n/shared/en.ftl"))?;
            let zh = parse_ftl_subset(&root.join("i18n/shared/zh-Hans.ftl"))?;
            validate_parity(&en, &zh)?;

            match action {
                I18nAction::Export => {
                    for (path, content) in export_targets(&root) {
                        if let Some(parent) = path.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        fs::write(&path, content)?;
                        println!("exported {}", path.strip_prefix(&root).unwrap_or(&path).display());
                    }
                    println!("i18n export succeeded ({} keys across en & zh-Hans).", en.len());
                }
                I18nAction::Check => {
                    for (path, expected) in export_targets(&root) {
                        let actual = fs::read_to_string(&path).with_context(|| {
                            format!(
                                "missing exported i18n file {}; run `cargo xtask i18n export`",
                                path.display()
                            )
                        })?;
                        if actual != expected {
                            bail!(
                                "exported i18n file {} is out of sync with i18n/shared/*.ftl; run `cargo xtask i18n export`",
                                path.display()
                            );
                        }
                    }
                    println!("i18n check passed ({} keys verified, exports up to date).", en.len());
                }
                I18nAction::Pseudo { out } => {
                    let target = out.unwrap_or_else(|| root.join("target/i18n/en-XA.ftl"));
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&target, build_pseudo_ftl(&en))?;
                    println!("generated pseudo-localized catalog at {}", target.display());
                }
            }
        }
    }
    Ok(())
}
