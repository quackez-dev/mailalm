# Attribution

MailALM includes code adapted from **MailCraft** (<https://github.com/ZIDAN44/mailcraft>), at commit
`c3510d134ebc3f2532a1922354fcad0d542c931e` (v0.41.0), dual-licensed under the MIT licence or the Apache
License 2.0, at your option (the same terms as MailALM).

MailCraft's copyright notice (from its `LICENSE-MIT`):

> Copyright (c) 2026 Zinadin Zidan and the MailCraft contributors

The MIT and Apache 2.0 licence texts are in MailALM's `LICENSE-MIT` and `LICENSE-APACHE`. Each adapted
file starts with a comment naming its origin and what changed. The copy was read and audited before use:
`audits/mailalm/reprise-net.md`, `reprise-oauth-graph.md` and `reprise-apercus.md` in CraftTools.

## Files

| MailALM file | MailCraft origin (commit `c3510d13`) | Licence |
|---|---|---|
| `crates/net/src/lib.rs` | `crates/net/src/lib.rs` | MIT OR Apache-2.0 |
| `crates/net/src/stream.rs` | `crates/net/src/stream.rs` | MIT OR Apache-2.0 |
| `crates/net/src/stream/trust.rs` | `crates/net/src/stream/trust.rs` | MIT OR Apache-2.0 |
| `crates/net/src/stream/trust/test_certs.rs` | `crates/net/src/stream/trust/test_certs.rs` | MIT OR Apache-2.0 |
| `crates/net/src/stream/trust/tests.rs` | `crates/net/src/stream/trust/tests.rs` | MIT OR Apache-2.0 |
| `crates/net/src/imap.rs` | `crates/net/src/protocols/imap.rs`, with `quote` from `crates/net/src/protocols.rs` and `days_from_civil` from `crates/model/src/dates.rs` | MIT OR Apache-2.0 |
| `crates/net/src/imap/conn.rs` | `crates/net/src/protocols/imap/conn.rs` | MIT OR Apache-2.0 |
| `crates/net/src/imap/quotes.rs` | `crates/net/src/protocols/imap/quotes.rs` | MIT OR Apache-2.0 |
| `crates/net/src/imap/sign_in.rs` | `crates/net/src/protocols/imap/sign_in.rs` | MIT OR Apache-2.0 |
| `crates/net/src/imap/folders.rs` | `crates/net/src/protocols/imap/folders.rs`, with `FolderRole::from_attribute` from `crates/model/src/folder.rs` | MIT OR Apache-2.0 |
| `crates/net/src/imap/messages.rs` | `crates/net/src/protocols/imap/messages.rs` | MIT OR Apache-2.0 |
| `crates/net/src/imap/idle.rs` | `crates/net/src/protocols/imap/idle.rs` | MIT OR Apache-2.0 |
| `crates/net/src/imap/utf7.rs` | `crates/model/src/encoding/utf7.rs` | MIT OR Apache-2.0 |
| `crates/net/src/imap/tests.rs` | `crates/net/src/protocols/imap/tests.rs` | MIT OR Apache-2.0 |
| `crates/net/src/smtp.rs` | `crates/net/src/protocols/smtp.rs` | MIT OR Apache-2.0 |
| `crates/net/src/base64.rs` | `encode` from `crates/model/src/encoding/base64.rs`, `b64url` from `crates/net/src/oauth.rs` | MIT OR Apache-2.0 |
| `crates/net/src/http.rs` | `crates/net/src/http.rs` | MIT OR Apache-2.0 |
| `crates/net/src/http/body.rs` | `crates/net/src/http/body.rs` | MIT OR Apache-2.0 |
| `crates/net/src/http/tests.rs` | `crates/net/src/http/tests.rs` | MIT OR Apache-2.0 |
| `crates/net/src/oauth.rs` | `crates/net/src/oauth.rs` | MIT OR Apache-2.0 |
| `crates/net/src/oauth/tests.rs` | the tests in `crates/net/src/oauth.rs` | MIT OR Apache-2.0 |
| `crates/net/src/graph.rs` | `crates/net/src/exchange/graph.rs` | MIT OR Apache-2.0 |
| `crates/net/src/graph/convert.rs` | `flags` from `crates/net/src/exchange/graph/flags.rs`, `address` from `crates/net/src/exchange/graph.rs` | MIT OR Apache-2.0 |
| `apps/mailalm/src/preview.rs` | `decode_pixels` from `crates/ui-egui/src/reading/attachments.rs`, `pdf_page` and `is_bold` from `crates/ui-egui/src/look/thumbs.rs` | MIT OR Apache-2.0 |
| `crates/net/src/graph/pim/convert.rs` | `rrule_of` and `recurrence_of` from `crates/net/src/exchange/graph_pim.rs` (the rest is MailALM's own) | MIT OR Apache-2.0 |
| `crates/model/src/pim/recurrence.rs` | `crates/model/src/pim/ical/recurrence.rs` | MIT OR Apache-2.0 |
| `crates/model/src/pim/ical.rs` | content lines, escaping, folding, dates and durations from `crates/model/src/pim/ical.rs`; a `VTIMEZONE`'s offsets from `crates/model/src/pim/ical/zones.rs` | MIT OR Apache-2.0 |

| `crates/pst/src/lib.rs` | `crates/pst/src/lib.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/util.rs` | `crates/pst/src/util.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/crc.rs` | `crates/pst/src/crc.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/crypt.rs` | `crates/pst/src/crypt.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/ndb.rs` | `crates/pst/src/ndb.rs`, with `crates/pst/src/ndb/sizes.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/ndb/header.rs` | `crates/pst/src/ndb/header.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/ndb/file.rs` | `crates/pst/src/ndb/file.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/ndb/btree.rs` | `crates/pst/src/ndb/btree.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/ndb/block.rs` | `crates/pst/src/ndb/block.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/ltp.rs` | `crates/pst/src/ltp.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/ltp/heap.rs` | `crates/pst/src/ltp/heap.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/ltp/tree.rs` | `crates/pst/src/ltp/tree.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/ltp/props.rs` | `crates/pst/src/ltp/props.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/ltp/table.rs` | `crates/pst/src/ltp/table.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/ltp/value.rs` | `crates/pst/src/ltp/value.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/messaging.rs` | `crates/pst/src/messaging.rs` | MIT OR Apache-2.0 |
| `crates/pst/src/messaging/object.rs` | `crates/pst/src/messaging/object.rs` | MIT OR Apache-2.0 |
| `crates/print/src/lib.rs` | `crates/print/src/lib.rs` and `crates/print/src/layout.rs` (plain text only) | MIT OR Apache-2.0 |
| `crates/print/src/tests.rs` | the tests of `crates/print/src/lib.rs` | MIT OR Apache-2.0 |

The phase 6 copies (calendars, recurrences, iCalendar) were audited in `audits/mailalm/reprise-pim.md`. The phase 10
copies (the Outlook data file reader, read only, and the PDF writer, plain text only) were audited in
`audits/mailalm/reprise-pst.md` and `reprise-print.md`; `crates/porting`, which uses them, is MailALM's own. The PDF
embeds egui's Ubuntu Light font (`epaint_default_fonts`, Ubuntu Font Licence 1.0, which allows embedding it in a
document).

The test certificates and keys in `crates/net/src/stream/trust/test_certs.rs` were made up for
MailCraft's tests; they are compiled into tests only and are used nowhere else.

## Druide's antidote-api-python

MailALM's Antidote bridge (`crates/antidote`) ports to Rust the protocol of **antidote-api-python** 1.1.0, the
integration API Druide informatique sent for Antidote (<https://github.com/DruideInformatiqueInc/antidote-api-python>),
under the MIT licence. No Python code is included: the messages, their fields and the conversation were rewritten in
Rust from it, and every check on what Antidote sends is MailALM's. The package was read and audited before use:
`audits/mailalm/reprise-antidote.md` in CraftTools.

Druide's copyright notice (from its `LICENSE`):

> © 2026 Druide informatique inc.

Its permission notice is the MIT licence text in MailALM's `LICENSE-MIT`. Each ported file starts with a comment
naming its origin.

| MailALM file | antidote-api-python 1.1.0 origin | Licence |
|---|---|---|
| `crates/antidote/src/protocol.rs` | `messages.py`, `requete_sortante.py`, `requete_entrante.py`, `params.py`, `reponses.py`, `configuration_texteur.py`, `zone_de_texte.py`, `info_style.py`, `style_texte.py`, `type_document.py`, `type_identifiant_cache.py`, the dispatch of `agent_connectix.py` | MIT |
| `crates/antidote/src/session.rs` | `agent_connectix.py`, `agent_texteur.py` | MIT |
| `crates/antidote/src/locate.rs` | `recupere_port_websocket.py`, `windows.py` | MIT |

## WordCraft

MailALM's MCP channel (`crates/control`) and its MCP server (`apps/mailalm-mcp`) include code adapted from
**WordCraft** (<https://github.com/storytold/wordcraft>), at commit `ca7f262a597c75da4a157b730c68aa2db8d12734`,
dual-licensed under the MIT licence or the Apache License 2.0, at your option (the same terms as MailALM).

WordCraft's copyright notice (from its `LICENSE-MIT`):

> Copyright (c) 2026 ArtCraft Team and the WordCraft contributors

Each adapted file starts with a comment naming its origin and what changed. The copy was read and audited
before use: `audits/mailalm/reprise-mcp.md` in CraftTools.

| MailALM file | WordCraft origin (commit `ca7f262a`) | Licence |
|---|---|---|
| `crates/control/src/key.rs` | `crates/control-key/src/lib.rs`; `random_key`, `write_key_file` and `keys_match` from `apps/wordcraft/src/control_server.rs` | MIT OR Apache-2.0 |
| `crates/control/src/wire.rs` | `read_bounded_line` from `crates/mcp/src/server.rs`; `discard_rest_of_line` from `apps/wordcraft/src/control_server.rs` | MIT OR Apache-2.0 |
| `crates/control/src/server.rs` | `apps/wordcraft/src/control_server.rs`; `ControlRequest` and its waiter from `crates/ui-egui/src/control.rs` | MIT OR Apache-2.0 |
| `crates/control/src/server/tests.rs` | some tests of `apps/wordcraft/src/control_server.rs` | MIT OR Apache-2.0 |
| `crates/control/src/client.rs` | `Remote` from `crates/mcp/src/backend.rs` | MIT OR Apache-2.0 |
| `apps/mailalm-mcp/src/rpc.rs` | `crates/mcp/src/server.rs` | MIT OR Apache-2.0 |
| `apps/mailalm-mcp/src/tools.rs` | `ToolResult` and the tool entry from `crates/mcp/src/tools.rs` | MIT OR Apache-2.0 |

The tool catalog, the arguments and answers, the app-side adapter, the journal and the tests of `apps/mailalm-mcp`
are MailALM's own.

## Inter (font)

`apps/mailalm/fonts/Inter-Regular.ttf`, `Inter-Medium.ttf`, `Inter-SemiBold.ttf` and `Inter-Bold.ttf` are the
static fonts of Inter 4.1 by The Inter Project Authors (https://github.com/rsms/inter), taken unchanged from the
release file `Inter-4.1.zip` (folder `extras/ttf`; SHA-256 of the zip
`9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e`). They are licensed under the SIL Open Font
License 1.1, copied in `apps/mailalm/fonts/Inter-LICENSE.txt`. MailALM embeds them as its interface font
(`apps/mailalm/src/fonts.rs`), the font of the validated mockups.

| File | SHA-256 |
|---|---|
| `Inter-Regular.ttf` | `40d692fce188e4471e2b3cba937be967878f631ad3ebbbdcd587687c7ebe0c82` |
| `Inter-Medium.ttf` | `97ad806f526e41546d46365bb3a393145f75b7b1568913db74549ad8b8dba872` |
| `Inter-SemiBold.ttf` | `78a843fade9d4612a5567302fb595b56976eb5fcebf4fea5a5912d638bafcde3` |
| `Inter-Bold.ttf` | `288316099b1e0a47a4716d159098005eef7c0066921f34e3200393dbdb01947f` |

## Public Suffix List

`crates/safety/data/public_suffix_list.dat` is the Public Suffix List (https://publicsuffix.org), unchanged, as
publicsuffix.org served it on 2026-12-09 (`VERSION: 2026-12-08_11-54-28_UTC`, commit
`d5115742d9ef78a8a001a1b6f8b3daca82a58ed1` of https://github.com/publicsuffix/list, checked identical to the
file of that commit). It is licensed under the Mozilla Public License 2.0 (its own header says so; the licence
text is at https://mozilla.org/MPL/2.0/). SHA-256:
`95467c8889d675b73b7c32c955376487a2403cc3dcd4736cd6ce7a09a89328e2` (checked by the build). MailALM reads it
with its own code (`crates/safety/src/psl.rs`) for the organizational domain of a sender's domain. It is updated
only on purpose, never at run time.
