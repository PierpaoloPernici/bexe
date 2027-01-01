//! Semantic styling for Basalt log lines in the TUI Logs tab.
//!
//! Mirrors the line shapes and color roles of Basalt's console formatter
//! (`serve/util/console.py` and `serve/util/loglevel.py`) using Bexe's
//! theme palette and respecting `NO_COLOR`.

use super::theme;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::borrow::Cow;

const SERVER: &str = "[server]";
const SERVER_PREFIX: &str = "[server] ";
const LABEL_WIDTH: usize = 8;

#[derive(Clone, Copy, Debug)]
pub(super) struct LogPalette {
    pub(super) accent: Style,
    pub(super) ok: Style,
    pub(super) warn: Style,
    pub(super) err: Style,
    pub(super) dim: Style,
    pub(super) value: Style,
    pub(super) label: Style,
}

impl LogPalette {
    pub(super) fn new(color: bool) -> Self {
        let tint = |c| {
            if color {
                Style::default().fg(c)
            } else {
                Style::default()
            }
        };
        Self {
            accent: tint(theme::ACCENT).add_modifier(Modifier::BOLD),
            ok: tint(theme::OK).add_modifier(Modifier::BOLD),
            warn: tint(theme::WARN).add_modifier(Modifier::BOLD),
            err: tint(theme::ERR).add_modifier(Modifier::BOLD),
            dim: tint(theme::FG_3),
            value: tint(theme::FG),
            label: tint(theme::FG).add_modifier(Modifier::BOLD),
        }
    }
}

/// Styles one retained log record into contiguous spans whose concatenated
/// text always equals `line` byte-for-byte.
pub(super) fn style_line<'a>(line: &'a str, palette: &LogPalette) -> Vec<Span<'a>> {
    if let Some(style) = severity_style(line, palette) {
        return vec![Span::styled(line, style)];
    }

    let Some(body) = line.strip_prefix(SERVER_PREFIX) else {
        return vec![Span::styled(line, palette.value)];
    };

    let mut out = vec![
        Span::styled(SERVER, palette.dim),
        Span::styled(" ", palette.value),
    ];

    if body.is_empty() {
        return out;
    }

    // Request completion: `[server] s1 done  pp=... end=stop ...`
    if let Some((slot, sep, verb, pad, tail)) = parse_slot_event(body, "done") {
        let outcome = end_outcome(tail)
            .map(|end| outcome_style(end, palette))
            .unwrap_or(palette.label);
        out.push(Span::styled(slot, palette.label));
        out.push(Span::styled(sep, palette.value));
        out.push(Span::styled(verb, outcome));
        out.push(Span::styled(pad, palette.value));
        paint_fields(tail, palette, true, Some(outcome), &mut out);
        return out;
    }

    // Prompt read progress: `[server] s1 read  pp=...`
    if let Some((slot, sep, verb, pad, tail)) = parse_slot_event(body, "read") {
        out.push(Span::styled(slot, palette.label));
        out.push(Span::styled(sep, palette.value));
        out.push(Span::styled(verb, palette.accent));
        out.push(Span::styled(pad, palette.value));
        paint_fields(tail, palette, true, None, &mut out);
        return out;
    }

    // Live generation status: `[server] live | s1 tg=... | total ...`
    if body.starts_with("live | ") {
        out.push(Span::styled("live", palette.accent));
        paint_fields(&body[4..], palette, true, None, &mut out);
        return out;
    }

    // Engine log path: keep the path plain even if it contains `=`
    if body.starts_with("engine log: ") {
        out.push(Span::styled("engine log:", palette.label));
        out.push(Span::styled(&body["engine log:".len()..], palette.value));
        return out;
    }

    // Startup tagged lines: `[server] <label><pad><text>`
    if let Some((label, pad, text)) = parse_tagged(body) {
        let role = if matches!(label, "ready" | "loaded") {
            palette.ok
        } else {
            palette.label
        };
        out.push(Span::styled(label, role));
        out.push(Span::styled(pad, palette.value));
        paint_fields(text, palette, false, None, &mut out);
        return out;
    }

    // Model startup line: `[server] <Model Name>  <key=val ...>`
    if let Some((name, pad, items)) = parse_model_line(body) {
        out.push(Span::styled(name, palette.accent));
        out.push(Span::styled(pad, palette.value));
        paint_fields(items, palette, false, None, &mut out);
        return out;
    }

    // Any other `[server]` line: dim the prefix and any `key=` labels
    paint_fields(body, palette, false, None, &mut out);
    out
}

/// Slices full-line styled spans to the exact byte range `[start..end]`,
/// preserving styles across wrapped rows.
pub(super) fn slice_spans<'a>(spans: &[Span<'a>], start: usize, end: usize) -> Line<'a> {
    let mut sliced = Vec::new();
    let mut pos = 0;
    for span in spans {
        let span_end = pos + span.content.len();
        let lo = start.max(pos);
        let hi = end.min(span_end);
        if lo < hi {
            let content = match &span.content {
                Cow::Borrowed(text) => Cow::Borrowed(&text[lo - pos..hi - pos]),
                Cow::Owned(text) => Cow::Owned(text[lo - pos..hi - pos].to_owned()),
            };
            sliced.push(Span::styled(content, span.style));
        }
        pos = span_end;
        if pos >= end {
            break;
        }
    }
    Line::from(sliced)
}

fn severity_style(line: &str, palette: &LogPalette) -> Option<Style> {
    if line.starts_with("Traceback (most recent call last):") {
        return Some(palette.err);
    }
    if let Some(rest) = line.strip_prefix(SERVER_PREFIX) {
        if rest.starts_with("error:") || rest.starts_with("error  ") {
            return Some(palette.err);
        }
        if rest.starts_with("warning:")
            || rest.starts_with("warning  ")
            || rest.starts_with("warn ")
        {
            return Some(palette.warn);
        }
        return None;
    }
    if line.starts_with("basalt error: ") {
        return Some(palette.err);
    }
    if line.starts_with("basalt warning: ") {
        return Some(palette.warn);
    }
    if (line.starts_with("basalt ") || line.starts_with("basalt-"))
        && let Some((tag, msg)) = line.split_once(": ")
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b' ')
    {
        if msg.starts_with("error: ") {
            return Some(palette.err);
        }
        if msg.starts_with("warning: ") {
            return Some(palette.warn);
        }
    }
    None
}

fn is_slot(token: &str) -> bool {
    let Some(rest) = token.strip_prefix('s') else {
        return false;
    };
    rest == "?" || (!rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

fn is_rate(token: &str) -> bool {
    let number = token
        .strip_suffix("tok/s")
        .or_else(|| token.strip_suffix("t/s"));
    let Some(num) = number else {
        return false;
    };
    if num.is_empty() {
        return false;
    }
    let mut dots = 0;
    let mut digits = 0;
    for b in num.bytes() {
        if b.is_ascii_digit() {
            digits += 1;
        } else if b == b'.' && dots == 0 {
            dots += 1;
        } else {
            return false;
        }
    }
    digits > 0
}

fn key_prefix_len(token: &str) -> Option<usize> {
    let bytes = token.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let mut idx = 1;
    while idx < bytes.len()
        && (bytes[idx].is_ascii_alphanumeric() || bytes[idx] == b'_' || bytes[idx] == b'-')
    {
        idx += 1;
    }
    if idx < bytes.len() && bytes[idx] == b'=' {
        Some(idx + 1)
    } else {
        None
    }
}

fn parse_slot_event<'a>(
    body: &'a str,
    verb: &str,
) -> Option<(&'a str, &'a str, &'a str, &'a str, &'a str)> {
    let space_idx = body.find(' ')?;
    let slot = &body[..space_idx];
    if !is_slot(slot) {
        return None;
    }
    let after_slot = &body[space_idx..];
    if !after_slot.starts_with(' ') {
        return None;
    }
    let after_space = &after_slot[1..];
    if !after_space.starts_with(verb) {
        return None;
    }
    let after_verb = &after_space[verb.len()..];
    if !after_verb.starts_with("  ") {
        return None;
    }
    let pad_len = after_verb.bytes().take_while(|b| *b == b' ').count();
    Some((
        slot,
        &after_slot[..1],
        &after_space[..verb.len()],
        &after_verb[..pad_len],
        &after_verb[pad_len..],
    ))
}

fn end_outcome(tail: &str) -> Option<&str> {
    tail.split(' ')
        .find_map(|tok| tok.strip_prefix("end="))
        .filter(|val| !val.is_empty())
}

fn outcome_style(end: &str, palette: &LogPalette) -> Style {
    match end {
        "stop" => palette.ok,
        "length" => palette.warn,
        "error" => palette.err,
        _ => palette.label,
    }
}

fn parse_tagged(body: &str) -> Option<(&str, &str, &str)> {
    let label_len = body.bytes().take_while(|b| b.is_ascii_lowercase()).count();
    if !(2..=LABEL_WIDTH).contains(&label_len) {
        return None;
    }
    let rest = &body[label_len..];
    let pad_len = rest.bytes().take_while(|b| *b == b' ').count();
    if pad_len == 0 {
        return None;
    }
    let label = &body[..label_len];
    let aligned = label_len < LABEL_WIDTH && label_len + pad_len == LABEL_WIDTH + 1;
    let special = matches!(label, "planning" | "starting") && pad_len == 1;
    if !aligned && !special {
        return None;
    }
    Some((label, &rest[..pad_len], &rest[pad_len..]))
}

fn has_key(text: &str) -> bool {
    text.split(' ').any(|tok| key_prefix_len(tok).is_some())
}

fn parse_model_line(body: &str) -> Option<(&str, &str, &str)> {
    let bytes = body.as_bytes();
    if bytes.is_empty() || bytes[0] == b' ' {
        return None;
    }
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b' ' {
            let pad_start = i;
            while i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
            let pad_len = i - pad_start;
            if pad_len >= 2 && i < bytes.len() {
                let items = &body[i..];
                if has_key(items) {
                    return Some((&body[..pad_start], &body[pad_start..i], items));
                }
            }
        } else {
            i += 1;
        }
    }
    None
}

fn paint_fields<'a>(
    text: &'a str,
    palette: &LogPalette,
    request: bool,
    end_style: Option<Style>,
    out: &mut Vec<Span<'a>>,
) {
    let mut i = 0;
    let bytes = text.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b' ' {
            let start = i;
            while i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
            out.push(Span::styled(&text[start..i], palette.value));
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i] != b' ' {
            i += 1;
        }
        let tok = &text[start..i];
        if let Some(eq_end) = key_prefix_len(tok) {
            let key = &tok[..eq_end - 1];
            let val = &tok[eq_end..];
            out.push(Span::styled(&tok[..eq_end], palette.dim));
            if !val.is_empty() {
                let val_style = if let Some(style) = end_style.filter(|_| key == "end") {
                    style
                } else if request && key == "tg" {
                    palette.accent
                } else if request && key == "acc" {
                    palette.ok
                } else if request && matches!(key, "pp" | "ttft") {
                    palette.label
                } else {
                    palette.value
                };
                out.push(Span::styled(val, val_style));
            }
        } else if request && is_slot(tok) {
            out.push(Span::styled(tok, palette.label));
        } else if request && is_rate(tok) {
            out.push(Span::styled(tok, palette.accent));
        } else {
            out.push(Span::styled(tok, palette.value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(spans: &[Span<'_>]) -> String {
        Line::from(spans.to_vec()).to_string()
    }

    fn style_for<'a>(spans: &'a [Span<'a>], needle: &str) -> Style {
        spans
            .iter()
            .find(|s| s.content.as_ref() == needle)
            .unwrap_or_else(|| panic!("span {needle:?} not found in {spans:?}"))
            .style
    }

    #[test]
    fn preserves_exact_text_across_all_shapes() {
        let palette = LogPalette::new(true);
        for line in [
            "[server] legend   pp=prompt read  tg=generation  c=cached",
            "[server] ready    http://127.0.0.1:8080/v1  api-key=on",
            "[server] network  http://192.168.1.25:8080/v1",
            "[server] engine   disk-cache=32768MiB kv=int8",
            "[server] adapter  Qwen4-pi, on Qwen4: adapter_model.safetensors",
            "[server] loaded   100%   47.2GiB 45.3s",
            "[server] Qwen 3.8 FN    reserve=832MiB ctx=262144 vision=gpu0",
            "[server] engine log: /home/pier/.cache/basalt/a=b/engine.log",
            "[server] s1 done  pp=100 tg=20 10.1t/s acc=61% ttft=0.2s end=stop",
            "[server] s2 read  pp=512",
            "[server] live | s1 tg=30 30.0t/s | total 1",
            "[server] error: failed to bind",
            "[server] warning: low memory",
            "basalt engine: error: out of memory",
            "basalt engine: warning: falling back",
            "Traceback (most recent call last):",
            "plain driver output",
            "[server] ",
        ] {
            assert_eq!(text_of(&style_line(line, &palette)), line);
        }
    }

    #[test]
    fn styles_startup_tagged_and_model_lines() {
        let p = LogPalette::new(true);

        let ready = style_line("[server] ready    http://127.0.0.1:8080/v1 api-key=on", &p);
        assert_eq!(style_for(&ready, "[server]"), p.dim);
        assert_eq!(style_for(&ready, "ready"), p.ok);
        assert_eq!(style_for(&ready, "api-key="), p.dim);
        assert_eq!(style_for(&ready, "on"), p.value);

        let legend = style_line("[server] legend   pp=prompt tg=generation", &p);
        assert_eq!(style_for(&legend, "legend"), p.label);
        assert_eq!(style_for(&legend, "pp="), p.dim);
        assert_eq!(style_for(&legend, "prompt"), p.value);

        let loaded = style_line("[server] loaded   100%   47.2GiB", &p);
        assert_eq!(style_for(&loaded, "loaded"), p.ok);

        let model = style_line(
            "[server] Qwen 3.8 FN    reserve=832MiB ctx=262144 vision=gpu0",
            &p,
        );
        assert_eq!(style_for(&model, "[server]"), p.dim);
        assert_eq!(style_for(&model, "Qwen 3.8 FN"), p.accent);
        assert_eq!(style_for(&model, "reserve="), p.dim);
        assert_eq!(style_for(&model, "832MiB"), p.value);
        assert_eq!(style_for(&model, "ctx="), p.dim);
        assert_eq!(style_for(&model, "262144"), p.value);

        let engine_log = style_line("[server] engine log: /tmp/foo=bar/engine.log", &p);
        assert_eq!(style_for(&engine_log, "engine log:"), p.label);
        assert_eq!(style_for(&engine_log, " /tmp/foo=bar/engine.log"), p.value);
    }

    #[test]
    fn styles_request_lines_and_outcomes() {
        let p = LogPalette::new(true);

        let stop = style_line(
            "[server] s1 done  pp=100 tg=20 10.1t/s acc=61% ttft=0.2s end=stop",
            &p,
        );
        assert_eq!(style_for(&stop, "s1"), p.label);
        assert_eq!(style_for(&stop, "done"), p.ok);
        assert_eq!(style_for(&stop, "pp="), p.dim);
        assert_eq!(style_for(&stop, "100"), p.label);
        assert_eq!(style_for(&stop, "tg="), p.dim);
        assert_eq!(style_for(&stop, "20"), p.accent);
        assert_eq!(style_for(&stop, "10.1t/s"), p.accent);
        assert_eq!(style_for(&stop, "acc="), p.dim);
        assert_eq!(style_for(&stop, "61%"), p.ok);
        assert_eq!(style_for(&stop, "ttft="), p.dim);
        assert_eq!(style_for(&stop, "0.2s"), p.label);
        assert_eq!(style_for(&stop, "end="), p.dim);
        assert_eq!(style_for(&stop, "stop"), p.ok);

        let length = style_line("[server] s2 done  end=length", &p);
        assert_eq!(style_for(&length, "done"), p.warn);
        assert_eq!(style_for(&length, "length"), p.warn);

        let err = style_line("[server] s? done  end=error", &p);
        assert_eq!(style_for(&err, "done"), p.err);
        assert_eq!(style_for(&err, "error"), p.err);

        let read = style_line("[server] s1 read  pp=512", &p);
        assert_eq!(style_for(&read, "s1"), p.label);
        assert_eq!(style_for(&read, "read"), p.accent);

        let live = style_line("[server] live | s1 tg=30 30.0tok/s", &p);
        assert_eq!(style_for(&live, "live"), p.accent);
        assert_eq!(style_for(&live, "s1"), p.label);
        assert_eq!(style_for(&live, "30.0tok/s"), p.accent);
    }

    #[test]
    fn styles_severity_lines_and_respects_no_color() {
        let p = LogPalette::new(true);
        for err_line in [
            "[server] error: failed",
            "[server] error  detail",
            "basalt engine: error: boom",
            "basalt error: legacy boom",
            "Traceback (most recent call last):",
        ] {
            let spans = style_line(err_line, &p);
            assert_eq!(spans.len(), 1);
            assert_eq!(spans[0].style, p.err);
        }
        for warn_line in [
            "[server] warning: careful",
            "[server] warning  detail",
            "[server] warn careful",
            "basalt engine: warning: fallback",
            "basalt warning: legacy fallback",
        ] {
            let spans = style_line(warn_line, &p);
            assert_eq!(spans.len(), 1);
            assert_eq!(spans[0].style, p.warn);
        }

        let no_color = LogPalette::new(false);
        for style in [
            no_color.accent,
            no_color.ok,
            no_color.warn,
            no_color.err,
            no_color.dim,
            no_color.value,
            no_color.label,
        ] {
            assert_eq!(style.fg, None);
        }
    }

    #[test]
    fn slice_spans_preserves_utf8_text_and_styles_across_wraps() {
        let p = LogPalette::new(true);
        let line = "[server] 界Modél    reserve=832MiB";
        let styled = style_line(line, &p);
        let split = "[server] 界Mod".len();
        let first = slice_spans(&styled, 0, split);
        let second = slice_spans(&styled, split, line.len());
        assert_eq!(first.to_string(), &line[..split]);
        assert_eq!(second.to_string(), &line[split..]);
        assert_eq!(first.spans[0].style, p.dim);
        assert_eq!(first.spans[2].style, p.accent);
        assert_eq!(second.spans[0].content.as_ref(), "él");
        assert_eq!(second.spans[0].style, p.accent);
        assert_eq!(second.spans[2].content.as_ref(), "reserve=");
        assert_eq!(second.spans[2].style, p.dim);
    }
}
