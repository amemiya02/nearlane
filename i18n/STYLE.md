# Nearlane Localization Style Guide (i18n/STYLE.md)

## 1. Core Rules (Architecture §10.6)

1. **Core never emits prose**: `nearlane-core` and `nearlaned` emit stable numeric message codes and structured parameters only.
2. **Protocol carries no localized strings**: Wire frames carry numeric codes only; `Error.detail` is English diagnostic log text only.
3. **User data is never translated**: Device names and file names are preserved verbatim; bidi controls are escaped only at display time.
4. **Disk paths are never localized**: `Nearlane/`, `.nearlane-staging-<id>/`, and duplicate suffix ` (2)` are identical in all locales.
5. **Logs and `--json` output are always English + stable codes**.

## 2. Simplified Chinese (`zh-Hans`) Typography & Punctuation

- Use full-width Chinese punctuation (`，`, `。`, `：`, `；`, `！`, `？`, `「」`, `（）`) in Chinese prose.
- Insert a single half-width space between Chinese characters and Latin letters or Arabic numerals (e.g. `已连接至 2 条链路`, `打开 Nearlane 接收`), except immediately adjacent to full-width punctuation.
- Keep binary capacity units in standard ASCII notation (`KiB`, `MiB`, `GiB`) with a leading space (`512 MiB`).
- Never concatenate sentence fragments in code; write complete grammatical templates with named placeholders.

## 3. Allowed Fluent Subset

To guarantee lossless export to Apple `.xcstrings`, Android `strings.xml`, and Windows `.resw`, files in `i18n/shared/` must use ONLY:

- Simple messages (`key = text`)
- Named variable placeholders (`{ $name }`)
- Single numeric plural selectors (`{ $count -> [one] ... *[other] ... }`)

Do not use custom Fluent functions, attributes, message references, or nested selectors in `i18n/shared/`.
