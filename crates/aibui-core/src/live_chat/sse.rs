//! Robuster UTF-8-sicherer SSE-Parser (`text/event-stream`) für Streaming-Antworten.

use reqwest::Response;

use crate::CoreError;
use crate::http::format_reqwest_error;
use crate::logging::mask_secrets;
use crate::provider::Provider;

/// Ein einzelnes Server-Sent-Event aus einem HTTP-Stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

/// Inkrementeller Byte-Parser, der UTF-8-Zeichen auch über Chunk-Grenzen hinweg sicher erhält.
#[derive(Debug, Default)]
pub struct SseParser {
    line_buf: Vec<u8>,
    current_event: Option<String>,
    data_lines: Vec<String>,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Speist einen neuen Byte-Chunk ein und liefert alle vollständig abgeschlossenen Events.
    pub fn push_bytes(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        let mut events = Vec::new();
        for &byte in chunk {
            if byte == b'\n' {
                if let Some(ev) = self.process_buffered_line() {
                    events.push(ev);
                }
            } else {
                self.line_buf.push(byte);
            }
        }
        events
    }

    /// Schließt den Stream am EOF ab und liefert ein ggf. noch offenes Event.
    pub fn finish(&mut self) -> Option<SseEvent> {
        if !self.line_buf.is_empty() {
            let emitted = self.process_buffered_line();
            if emitted.is_some() {
                return emitted;
            }
        }
        self.flush_event()
    }

    fn process_buffered_line(&mut self) -> Option<SseEvent> {
        if self.line_buf.last() == Some(&b'\r') {
            self.line_buf.pop();
        }
        let line = String::from_utf8_lossy(&self.line_buf).into_owned();
        self.line_buf.clear();
        self.process_line(&line)
    }

    fn process_line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            return self.flush_event();
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = split_sse_field(line);
        match field {
            "event" => {
                self.current_event = Some(value.to_string());
                None
            }
            "data" => {
                self.data_lines.push(value.to_string());
                None
            }
            _ => None,
        }
    }

    fn flush_event(&mut self) -> Option<SseEvent> {
        let event = self.current_event.take();
        if self.data_lines.is_empty() {
            return None;
        }
        let data = self.data_lines.join("\n");
        self.data_lines.clear();
        Some(SseEvent { event, data })
    }
}

fn split_sse_field(line: &str) -> (&str, &str) {
    let Some((field, rest)) = line.split_once(':') else {
        return (line, "");
    };
    let value = rest.strip_prefix(' ').unwrap_or(rest);
    (field, value)
}

/// Liest eine HTTP-Antwort als SSE-Stream; bricht bei Nicht-2xx mit maskierter Fehlermeldung ab.
pub async fn consume_sse_response<F>(
    provider: Provider,
    mut response: Response,
    mut on_event: F,
) -> Result<(), CoreError>
where
    F: FnMut(SseEvent) -> Result<(), CoreError>,
{
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        let message = crate::live_chat::extract_api_error_message(&body);
        return Err(CoreError::Provider {
            provider: provider.display_name().to_string(),
            message: format!("HTTP {}: {}", status.as_u16(), mask_secrets(&message)),
        });
    }

    let mut parser = SseParser::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| format_reqwest_error(provider, &err))?
    {
        for event in parser.push_bytes(&chunk) {
            on_event(event)?;
        }
    }
    if let Some(event) = parser.finish() {
        on_event(event)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_split_utf8_crlf_comments_and_multiline_data() {
        let raw = ": keep-alive\r\nevent: response.output_text.delta\r\ndata: {\"text\":\"ÄÖÜ\"}\r\ndata: nächste\r\n\r\ndata: Ende 😊";
        let mut parser = SseParser::new();
        let mut events = Vec::new();
        for byte in raw.as_bytes() {
            events.extend(parser.push_bytes(std::slice::from_ref(byte)));
        }
        if let Some(last) = parser.finish() {
            events.push(last);
        }

        assert_eq!(events.len(), 2);
        assert_eq!(
            events[0].event.as_deref(),
            Some("response.output_text.delta")
        );
        assert_eq!(events[0].data, "{\"text\":\"ÄÖÜ\"}\nnächste");
        assert_eq!(events[1].event, None);
        assert_eq!(events[1].data, "Ende 😊");
    }

    #[test]
    fn ignores_empty_frames_and_event_without_data() {
        let raw = "\n\nevent: ping\n\n: comment\n\n";
        let mut parser = SseParser::new();
        let mut events = parser.push_bytes(raw.as_bytes());
        if let Some(last) = parser.finish() {
            events.push(last);
        }
        assert!(events.is_empty());
    }
}
