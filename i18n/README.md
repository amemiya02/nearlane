# Words

`shared/en.ftl` and `shared/zh-Hans.ftl` hold every word people see, on every platform and in the command line. English and Simplified Chinese
are equals: neither is a fallback for the other.

- `cargo xtask i18n export` turns them into code and resources for each platform. A missing word or a wrong parameter is a compile error there.
- `cargo xtask i18n check` runs in CI. It fails if a language lacks a word, if nothing uses a word, or if a generated file is outdated.

## Rules

- The engine speaks in codes (`unreachable`), never in sentences. Each code has a word `error-<code>`.
- Logs, `--json` and what travels between devices are never translated. Neither are names of devices, files and folders.
- Never join parts of sentences in code. Write whole sentences with variables such as `{ $name }`.
- Only messages, variables and one plural by `$count` are allowed, because every platform has to express them.
- Say what happens and what to do, not what went wrong inside. No exclamation marks, no "please", no "successfully".
- English: headline case for titles and buttons, sentence case for everything else.
- 中文：使用全角标点；中文与西文、数字之间留一个空格；按钮用动词；不用「您」。

## Terms

| English | 简体中文 | Meaning |
| --- | --- | --- |
| My Devices | 我的设备 | Paired with each other. They send without asking |
| Nearby | 附近 | Everyone else in the same network. They have to ask |
| pair | 配对 | Make a device one of My Devices |
| code | 验证码 | Six digits that both devices show. If they differ, someone is in between |
| Activity | 传输记录 | Everything sent and received |
| item | 项目 | A file or a folder |
| message | 消息 | Text that is sent without a file |
| programs | 可执行程序 | Files that can run |

In code, My Devices are the *fleet*, everyone else is a *guest*, and the code is the *SAS*.
