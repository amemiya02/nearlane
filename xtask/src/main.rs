//! Turns the shared catalog of words into code for each platform, so that a missing word or a
//! wrong parameter is a compile error there.

mod export;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use fluent_syntax::ast::{Entry, Expression, InlineExpression, Pattern, PatternElement, VariantKey};

#[derive(Parser)]
#[command(name = "xtask")]
enum Cli {
    /// Words shared by all platforms
    #[command(subcommand)]
    I18n(I18n),
}

#[derive(Subcommand)]
enum I18n {
    /// Write the generated files
    Export,
    /// Fail if a language lacks a word, nothing uses it or a generated file is outdated
    Check,
}

/// One text in one language. Without a plural, `one` and `other` are the same.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Text {
    one: Vec<Part>,
    other: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Literal(String),
    Variable(String),
}

/// One text in both languages.
#[derive(Debug)]
struct Word {
    key: String,
    /// In alphabetical order.
    variables: BTreeSet<String>,
    en: Text,
    zh: Text,
}

/// The variable that is a number and may select a plural.
const COUNT: &str = "count";

impl Text {
    fn variables(&self) -> BTreeSet<String> {
        let variable = |part: &Part| match part {
            Part::Variable(name) => Some(name.clone()),
            Part::Literal(_) => None,
        };
        self.one.iter().chain(&self.other).filter_map(variable).collect()
    }

    fn has_plural(&self) -> bool {
        self.one != self.other
    }
}

fn parse(source: &str) -> Result<BTreeMap<String, Text>> {
    let resource = fluent_syntax::parser::parse(source).map_err(|(_, errors)| anyhow::anyhow!("{errors:?}"))?;
    let mut texts = BTreeMap::new();
    for entry in resource.body {
        let message = match entry {
            Entry::Message(message) => message,
            Entry::Comment(_) | Entry::GroupComment(_) | Entry::ResourceComment(_) => continue,
            other => bail!("unsupported syntax: {other:?}"),
        };
        let key = message.id.name;
        ensure!(message.attributes.is_empty(), "{key} has attributes");
        let text = parse_text(&message.value.context("a word is empty")?).with_context(|| key.to_owned())?;
        ensure!(texts.insert(key.to_owned(), text).is_none(), "{key} appears twice");
    }
    Ok(texts)
}

fn parse_text(pattern: &Pattern<&str>) -> Result<Text> {
    let [PatternElement::Placeable { expression: Expression::Select { selector, variants } }] = &pattern.elements[..]
    else {
        let parts = parse_parts(pattern)?;
        return Ok(Text { one: parts.clone(), other: parts });
    };
    ensure!(
        matches!(selector, InlineExpression::VariableReference { id } if id.name == COUNT),
        "plurals depend on ${COUNT}"
    );
    let (mut one, mut other) = (None, None);
    for variant in variants {
        match &variant.key {
            VariantKey::Identifier { name: "one" } => one = Some(parse_parts(&variant.value)?),
            VariantKey::Identifier { name: "other" } => other = Some(parse_parts(&variant.value)?),
            key => bail!("unsupported plural {key:?}"),
        }
    }
    Ok(Text { one: one.context("no [one]")?, other: other.context("no [other]")? })
}

fn parse_parts(pattern: &Pattern<&str>) -> Result<Vec<Part>> {
    let part = |element: &PatternElement<&str>| match element {
        PatternElement::TextElement { value } => Ok(Part::Literal((*value).to_owned())),
        PatternElement::Placeable { expression: Expression::Inline(InlineExpression::VariableReference { id }) } => {
            Ok(Part::Variable(id.name.to_owned()))
        }
        other => bail!("unsupported syntax: {other:?}"),
    };
    pattern.elements.iter().map(part).collect()
}

fn combine(en: BTreeMap<String, Text>, mut zh: BTreeMap<String, Text>) -> Result<Vec<Word>> {
    let mut words = Vec::new();
    for (key, en) in en {
        let zh = zh.remove(&key).with_context(|| format!("{key} has no Chinese text"))?;
        let variables = en.variables();
        ensure!(variables == zh.variables(), "{key} uses different variables");
        ensure!(!zh.has_plural(), "{key}: Chinese has no plural");
        words.push(Word { key, variables, en, zh });
    }
    ensure!(zh.is_empty(), "no English text for {:?}", zh.keys());
    Ok(words)
}

/// Append everything people wrote below `folder`.
fn read_code(folder: &Path, generated: &[PathBuf], code: &mut String) -> Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if path.is_dir() && !name.starts_with('.') && !["target", "build", "bin", "obj"].contains(&&*name) {
            read_code(&path, generated, code)?;
        }
        let extension = path.extension().unwrap_or_default();
        let is_code = ["rs", "swift", "kt", "cs", "xaml", "xml"].iter().any(|code| extension == *code);
        if is_code && path.is_file() && !generated.contains(&path) {
            code.push_str(&fs::read_to_string(&path)?);
        }
    }
    Ok(())
}

/// Whether `code` mentions the word as any platform would, like `words.a_b()`, `Words.aB` or
/// `R.string.a_b`. Error words are looked up by code.
fn is_used(key: &str, code: &str) -> bool {
    let mentions = |name: String| {
        code.match_indices(&name).any(|(at, _)| {
            let after = code[at + name.len()..].chars().next();
            code[..at].ends_with(['.', '/', ':']) && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    };
    key.starts_with(export::ERROR)
        || mentions(export::snake(key))
        || mentions(export::camel(key))
        || mentions(export::pascal(key))
}

fn main() -> Result<()> {
    let Cli::I18n(command) = Cli::parse();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().context("no workspace")?;
    let read = |name: &str| -> Result<_> {
        let path = root.join("i18n/shared").join(name);
        parse(&fs::read_to_string(&path)?).with_context(|| path.display().to_string())
    };
    let words = combine(read("en.ftl")?, read("zh-Hans.ftl")?)?;
    let files = export::files(&words);
    if matches!(command, I18n::Check) {
        let generated: Vec<_> = files.iter().map(|(path, _)| root.join(path)).collect();
        let mut code = String::new();
        for folder in ["crates", "platforms"] {
            read_code(&root.join(folder), &generated, &mut code)?;
        }
        let unused: Vec<_> = words.iter().map(|word| &word.key).filter(|key| !is_used(key, &code)).collect();
        ensure!(unused.is_empty(), "nothing uses these words: {unused:?}");
    }
    for (path, content) in files {
        let path = root.join(path);
        if matches!(command, I18n::Export) {
            fs::create_dir_all(path.parent().context("no folder")?)?;
            fs::write(&path, content)?;
        } else {
            let current = fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
            ensure!(current == content, "{} is outdated, run `cargo xtask i18n export`", path.display());
        }
    }
    println!("{} words in 2 languages are up to date", words.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(en: &str, zh: &str) -> Result<Vec<Word>> {
        combine(parse(en)?, parse(zh)?)
    }

    /// The desktop apps replace a service of another version, and would do so again and again.
    #[test]
    fn all_apps_have_the_version_of_the_service() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        for (file, before, after) in [
            ("platforms/apple/project.yml", "MARKETING_VERSION: \"", "\""),
            ("platforms/android/app/build.gradle.kts", "versionName = \"", "\""),
            ("platforms/linux/Cargo.toml", "\nversion = \"", "\""),
            ("platforms/windows/Nearlane.App/Nearlane.App.csproj", "<Version>", "</Version>"),
        ] {
            let line = format!("{before}{}{after}", env!("CARGO_PKG_VERSION"));
            let content = fs::read_to_string(root.join(file)).unwrap().replace("\r\n", "\n");
            assert!(content.contains(&line), "{file} has another version");
        }
    }

    #[test]
    fn mistakes_in_the_catalog_are_found() {
        for (en, zh, mistake) in [
            ("a = A\n", "", "a has no Chinese text"),
            ("", "a = 甲\n", "no English text"),
            ("a = { $name }\n", "a = 甲\n", "a uses different variables"),
            ("a = A\na = B\n", "a = 甲\n", "a appears twice"),
            ("a = { NUMBER($count) }\n", "a = 甲\n", "a"),
        ] {
            let found = words(en, zh).unwrap_err().to_string();
            assert!(found.contains(mistake), "{found}");
        }
    }

    #[test]
    fn unused_words_are_found() {
        for code in ["words.a_b()", "Words.aB(name: n)", "Words.AB;", "R.string.a_b)", "@string/a_b\""] {
            assert!(is_used("a-b", code), "{code}");
        }
        for code in ["", "a_b", "words.a_b_c()", "Words.aBc"] {
            assert!(!is_used("a-b", code), "{code}");
        }
    }

    #[test]
    fn special_characters_and_plurals_survive_in_every_language() {
        let en = "a-b = { $count ->\n    [one] \"{ $name }\" & 1%\n   *[other] It's { $count } \\ { $name }\n}\n";
        let words = words(en, "a-b = “{ $name }”{ $count }\n").unwrap();
        let files: BTreeMap<_, _> = export::files(&words).into_iter().collect();
        let file = |end: &str| files.iter().find(|(path, _)| path.ends_with(end)).unwrap().1.as_str();
        assert!(file("words.rs").contains(r#"(Self::En, 1) => format!("\"{name}\" & 1%"),"#));
        assert!(file("Words.swift").contains(r#""It's \(count) \\ \(name)""#));
        assert!(file("Words.cs").contains(r#"$"It's {count} \\ {name}""#));
        assert!(file("values/strings.xml").contains(r#"<item quantity="other">It\'s %1$d \\ %2$s</item>"#));
        assert!(file("values/strings.xml").contains(r#"<item quantity="one">\"%2$s\" &amp; 1%%</item>"#));
        assert!(file("values-zh-rCN/strings.xml").contains(r#"<item quantity="other">“%2$s”%1$d</item>"#));
    }
}
