//! Render EQP report payloads as Markdown, single-page HTML, or PDF.
//!
//! The webserver owns data collection. It supplies `input_data` containing a
//! single EQP report or a bulk index report. This compute module owns only the
//! deterministic rendering and file creation step.

use chrono::Utc;
use printpdf::{
    BuiltinFont, Mm, Op, PdfDocument, PdfFontHandle, PdfPage, PdfSaveOptions, Point, Pt, TextItem,
};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

const PDF_LINES_PER_PAGE: usize = 48;
const PDF_CHARACTERS_PER_LINE: usize = 90;

#[derive(Debug, Error)]
pub enum ConversionError {
    #[error("output filename must be a non-empty filename, not a path")]
    InvalidOutputFilename,

    #[error("invalid PDF export input: {0}")]
    InvalidInputData(String),

    #[error("could not write converted file: {0}")]
    Io(#[from] std::io::Error),
}

/// Convert an EQP report payload to Markdown.
///
/// `output_filepath` is the takeout root. The generated file is written to
/// `output_filepath/MD/output_filename_timestamp(UTC).md`.
pub fn convert_to_markdown(
    input_data: &str,
    output_filename: &str,
    output_filepath: impl AsRef<Path>,
) -> Result<PathBuf, ConversionError> {
    let output_path = prepare_output_path(output_filename, output_filepath.as_ref(), "MD", "md")?;
    fs::write(&output_path, render_markdown(input_data))?;
    Ok(output_path)
}

/// Convert an EQP report payload to a standalone HTML document.
pub fn convert_to_html(
    input_data: &str,
    output_filename: &str,
    output_filepath: impl AsRef<Path>,
) -> Result<PathBuf, ConversionError> {
    let output_path =
        prepare_output_path(output_filename, output_filepath.as_ref(), "HTML", "html")?;
    fs::write(&output_path, render_html(input_data))?;
    Ok(output_path)
}

/// Convert an EQP report payload to a basic searchable PDF.
pub fn convert_to_pdf(
    input_data: &str,
    output_filename: &str,
    output_filepath: impl AsRef<Path>,
) -> Result<PathBuf, ConversionError> {
    let output_path =
        prepare_output_path(output_filename, output_filepath.as_ref(), "PDF", "pdf")?;
    let markdown = render_markdown(input_data);
    write_pdf_from_markdown(&markdown, "EDMS EQP report", &output_path)?;
    Ok(output_path)
}

/// Generate PDF exports for an EDMS collection.
///
/// `per_eqp` creates one PDF for every EQP.
/// `collection` creates one PDF containing all EQPs.
///
/// Files are written under:
/// `export_root/pdfs/pdf_<collection_name>_<timestampUTC>/`
pub fn export_pdf_collection(
    input_data: &str,
    collection_name: &str,
    mode: &str,
    export_root: impl AsRef<Path>,
) -> Result<PathBuf, ConversionError> {
    validate_output_component(collection_name)?;

    if mode != "per_eqp" && mode != "collection" {
        return Err(ConversionError::InvalidInputData(format!(
            "unsupported PDF mode '{mode}'; expected 'per_eqp' or 'collection'"
        )));
    }

    let payload: Value = serde_json::from_str(input_data)
        .map_err(|error| ConversionError::InvalidInputData(error.to_string()))?;

    let endpoints = payload
        .get("endpoints")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            ConversionError::InvalidInputData(
                "input_data must contain an 'endpoints' array".to_string(),
            )
        })?;

    let timestamp = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let export_directory = export_root
        .as_ref()
        .join("pdfs")
        .join(format!("pdf_{collection_name}_{timestamp}"));

    fs::create_dir_all(&export_directory)?;

    write_export_metadata(
        &export_directory,
        collection_name,
        &timestamp,
        mode,
        endpoints,
    )?;

    match mode {
        "per_eqp" => {
            for endpoint in endpoints {
                write_single_eqp_pdf(endpoint, &export_directory)?;
            }
        }
        "collection" => {
            write_combined_collection_pdf(endpoints, collection_name, &export_directory)?;
        }
        _ => unreachable!(),
    }

    Ok(export_directory)
}

fn write_single_eqp_pdf(
    endpoint: &Value,
    export_directory: &Path,
) -> Result<(), ConversionError> {
    let eid = report_eid(endpoint).ok_or_else(|| {
        ConversionError::InvalidInputData("each endpoint must contain an EID".to_string())
    })?;

    validate_output_component(eid)?;

    let output_path = export_directory.join(format!("{eid}.pdf"));
    let markdown = render_markdown(&endpoint.to_string());

    write_pdf_from_markdown(&markdown, &format!("EDMS EQP report: {eid}"), &output_path)
}

fn write_combined_collection_pdf(
    endpoints: &[Value],
    collection_name: &str,
    export_directory: &Path,
) -> Result<(), ConversionError> {
    let output_path = export_directory.join(format!("{collection_name}.pdf"));
    let mut document = PdfDocument::new(&format!("EDMS collection: {collection_name}"));
    let mut pages = Vec::new();

    for endpoint in endpoints {
        let markdown = render_markdown(&endpoint.to_string());
        append_markdown_pages(&mut pages, &markdown);
    }

    if pages.is_empty() {
        append_markdown_pages(
            &mut pages,
            "# EDMS collection export\n\nNo endpoints supplied.",
        );
    }

    let bytes = document
        .with_pages(pages)
        .save(&PdfSaveOptions::default(), &mut Vec::new());
    fs::write(output_path, bytes)?;

    Ok(())
}

fn write_export_metadata(
    export_directory: &Path,
    collection_name: &str,
    timestamp: &str,
    mode: &str,
    endpoints: &[Value],
) -> Result<(), ConversionError> {
    let mut records = Vec::new();

    for endpoint in endpoints {
        let eid = report_eid(endpoint).unwrap_or("Unknown");
        let crud = field_string(endpoint, &["crud", "method"]).unwrap_or("UNCLASSIFIED");
        let endpoint_string =
            field_string(endpoint, &["endpoint_string", "endpoint_str", "path"])
                .unwrap_or("Unknown");

        let (endpoint_path, query_params) = split_endpoint_query_params(endpoint_string);

        let qp_data = endpoint
            .get("qp_data")
            .or_else(|| endpoint.get("qps"))
            .and_then(Value::as_array);

        match qp_data {
            Some(qps) if !qps.is_empty() => {
                for qp in qps {
                    let request_number = qp.get("request_number").and_then(Value::as_i64);

                    records.push(serde_json::json!({
                        "eid": eid,
                        "crud_type": crud,
                        "endpoint": endpoint_path,
                        "qp": request_number,
                        "query_params": query_params
                    }));
                }
            }
            _ => {
                records.push(serde_json::json!({
                    "eid": eid,
                    "crud_type": crud,
                    "endpoint": endpoint_path,
                    "qp": Value::Null,
                    "query_params": query_params
                }));
            }
        }
    }

    let metadata = serde_json::json!({
        "collection_name": collection_name,
        "created_at_utc": timestamp,
        "fields": [
            "EID",
            "CRUD Type",
            "Endpoint",
            "QP",
            "Query Params"
        ],
        "pdf_mode": mode,
        "records": records
    });

    let serialized = serde_json::to_string_pretty(&metadata)
        .map_err(|error| ConversionError::InvalidInputData(error.to_string()))?;

    fs::write(export_directory.join("metadata.json"), serialized)?;

    Ok(())
}

fn split_endpoint_query_params(endpoint: &str) -> (String, String) {
    match endpoint.split_once('?') {
        Some((path, query)) => {
            let query = query
                .split_once('#')
                .map(|(query, _)| query)
                .unwrap_or(query);

            (path.to_string(), query.to_string())
        }
        None => (endpoint.to_string(), String::new()),
    }
}

fn write_pdf_from_markdown(
    markdown: &str,
    title: &str,
    output_path: &Path,
) -> Result<(), ConversionError> {
    let mut document = PdfDocument::new(title);
    let mut pages = Vec::new();

    append_markdown_pages(&mut pages, markdown);

    let bytes = document
        .with_pages(pages)
        .save(&PdfSaveOptions::default(), &mut Vec::new());
    fs::write(output_path, bytes)?;

    Ok(())
}

/// Convert the headings and JSON fences used by the existing Markdown reports.
/// Keep the contents of code blocks unchanged apart from visual word wrapping.
fn pdf_lines(markdown: &str) -> Vec<(String, BuiltinFont, f32)> {
    let mut lines = Vec::new();
    let mut in_code = false;

    for source in markdown.lines() {
        if (!in_code && source.starts_with("```")) || (in_code && source == "```") {
            in_code = !in_code;
            continue;
        }

        let (text, font, size) = if !in_code {
            if let Some(title) = source.strip_prefix("# ") {
                (title, BuiltinFont::CourierBold, 14.0)
            } else if let Some(heading) = source.strip_prefix("## ") {
                (heading, BuiltinFont::CourierBold, 12.0)
            } else {
                (source, BuiltinFont::Courier, 9.0)
            }
        } else {
            (source, BuiltinFont::Courier, 9.0)
        };

        // Interpret only the inline formatting generated by render_eqp_markdown.
        // Do not remove Markdown-like characters from JSON or arbitrary values.
        let mut text = text.to_string();
        if !in_code {
            for label in ["CRUD:", "EID:", "Endpoint String:", "QP pairs:"] {
                let prefix = format!("- **{label}** ");
                if let Some(value) = text.strip_prefix(prefix.as_str()) {
                    let value = if label == "Endpoint String:" {
                        value.strip_prefix('`').and_then(|v| v.strip_suffix('`')).unwrap_or(value)
                    } else {
                        value
                    };
                    text = format!("{label} {value}");
                    break;
                }
            }
        }

        // Courier is monospaced; scale the character limit for larger headings.
        let width = (PDF_CHARACTERS_PER_LINE as f32 * 9.0 / size) as usize;
        if text.is_empty() {
            lines.push((String::new(), font, size));
        } else {
            lines.extend(wrap_lines(&text, width).into_iter().map(|line| (line, font, size)));
        }
    }
    lines
}

/// Each call begins on a new page, so one EQP may occupy several pages.
fn append_markdown_pages(pages: &mut Vec<PdfPage>, markdown: &str) {
    let mut lines = pdf_lines(markdown);
    while lines.last().is_some_and(|(text, _, _)| text.trim().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        pages.push(create_pdf_page(&[]));
    } else {
        for page_lines in lines.chunks(PDF_LINES_PER_PAGE) {
            pages.push(create_pdf_page(page_lines));
        }
    }
}

fn create_pdf_page(page_lines: &[(String, BuiltinFont, f32)]) -> PdfPage {
    let mut operations = Vec::new();
    for (row, (line, font, size)) in page_lines.iter().enumerate() {
        // A fixed 5.3 mm baseline interval accommodates the larger headings.
        operations.extend([
            Op::StartTextSection,
            Op::SetTextCursor {
                pos: Point::new(Mm(18.0), Mm(279.0 - row as f32 * 5.3)),
            },
            Op::SetFont {
                font: PdfFontHandle::Builtin(*font),
                size: Pt(*size),
            },
            Op::ShowText {
                items: vec![TextItem::Text(line.clone())],
            },
            Op::EndTextSection,
        ]);
    }
    PdfPage::new(Mm(210.0), Mm(297.0), operations)
}

fn validate_output_component(value: &str) -> Result<(), ConversionError> {
    let supplied = Path::new(value);

    if value.trim().is_empty()
        || supplied.file_name().is_none()
        || supplied.file_name() != Some(supplied.as_os_str())
    {
        return Err(ConversionError::InvalidOutputFilename);
    }

    Ok(())
}

fn prepare_output_path(
    output_filename: &str,
    output_filepath: &Path,
    format_directory: &str,
    extension: &str,
) -> Result<PathBuf, ConversionError> {
    let supplied = Path::new(output_filename);
    if output_filename.trim().is_empty()
        || supplied.file_name().is_none()
        || supplied.file_name() != Some(supplied.as_os_str())
    {
        return Err(ConversionError::InvalidOutputFilename);
    }

    let stem = supplied
        .file_stem()
        .and_then(|value| value.to_str())
        .filter(|value| !value.trim().is_empty())
        .ok_or(ConversionError::InvalidOutputFilename)?;
    let timestamp = Utc::now().format("%Y%m%dT%H%M%SZ");
    let directory = output_filepath.join(format_directory);
    fs::create_dir_all(&directory)?;
    Ok(directory.join(format!("{stem}_{timestamp}.{extension}")))
}

fn render_markdown(input_data: &str) -> String {
    match serde_json::from_str::<Value>(input_data) {
        Ok(value) if is_index_report(&value) => render_index_markdown(&value),
        Ok(value) if report_eid(&value).is_some() => render_eqp_markdown(&value),
        Ok(value) => format!(
            "# EDMS export\n\n```json\n{}\n```\n",
            pretty_json(&value)
        ),
        Err(_) => format!("# EDMS export\n\n{input_data}\n"),
    }
}

fn render_eqp_markdown(value: &Value) -> String {
    let eid = report_eid(value).unwrap_or("Unknown");
    let crud = field_string(value, &["crud", "method"]).unwrap_or("UNCLASSIFIED");
    let endpoint = field_string(value, &["endpoint_string", "endpoint_str", "path"])
        .unwrap_or("Unknown");
    let mut output = format!(
        "# EQP Report: {eid}\n\n## Endpoint\n\n- **CRUD:** {crud}\n- **EID:** {eid}\n- **Endpoint String:** `{endpoint}`\n\n## Tags per EQP\n\n"
    );

    let tags = value.get("tags").and_then(Value::as_array);
    if let Some(tags) = tags.filter(|tags| !tags.is_empty()) {
        for tag in tags {
            output.push_str(&format!("- {}\n", tag.as_str().unwrap_or("Unknown")));
        }
    } else {
        output.push_str("No tags supplied.\n");
    }

    output.push_str("\n## QP data for EID\n\n");
    if let Some(qp_data) = value.get("qp_data").or_else(|| value.get("qps")) {
        output.push_str(&format!("```json\n{}\n```\n", pretty_json(qp_data)));
    } else if let Some(count) = value.get("qpPairs").and_then(Value::as_u64) {
        output.push_str(&format!("- **QP pairs:** {count}\n"));
    } else {
        output.push_str("No QP data supplied.\n");
    }
    output
}

fn render_index_markdown(value: &Value) -> String {
    let mut output = String::from("# EQP Report Index\n\n## Stats\n\n");
    output.push_str(&format!(
        "```json\n{}\n```\n\n## Endpoints\n\n| CRUD | EID | Endpoint String |\n|---|---|---|\n",
        pretty_json(value.get("stats").unwrap_or(&Value::Null))
    ));
    if let Some(endpoints) = value.get("endpoints").and_then(Value::as_array) {
        for endpoint in endpoints {
            let crud = field_string(endpoint, &["crud", "method"]).unwrap_or("UNCLASSIFIED");
            let eid = report_eid(endpoint).unwrap_or("Unknown");
            let endpoint_string =
                field_string(endpoint, &["endpoint_string", "endpoint_str", "path"])
                    .unwrap_or("Unknown");
            output.push_str(&format!(
                "| {} | {} | {} |\n",
                escape_markdown_cell(crud),
                escape_markdown_cell(eid),
                escape_markdown_cell(endpoint_string)
            ));
        }
    }
    output
}

fn render_html(input_data: &str) -> String {
    let content = match serde_json::from_str::<Value>(input_data) {
        Ok(value) if is_index_report(&value) => render_index_html(&value),
        Ok(value) if report_eid(&value).is_some() => render_eqp_html(&value),
        Ok(value) => format!("<h1>EDMS export</h1><pre><code>{}</code></pre>", escape_html(&pretty_json(&value))),
        Err(_) => format!("<h1>EDMS export</h1><pre><code>{}</code></pre>", escape_html(input_data)),
    };
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\">\n  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n  <title>EDMS EQP report</title>\n  <style>body{{font:16px/1.5 system-ui,sans-serif;max-width:960px;margin:2rem auto;padding:0 1rem}}table{{border-collapse:collapse;width:100%}}th,td{{border:1px solid #bbb;padding:.5rem;text-align:left}}pre{{background:#f5f5f5;padding:1rem;overflow:auto}}</style>\n</head>\n<body>\n{content}\n</body>\n</html>\n"
    )
}

fn render_eqp_html(value: &Value) -> String {
    let eid = escape_html(report_eid(value).unwrap_or("Unknown"));
    let crud = escape_html(field_string(value, &["crud", "method"]).unwrap_or("UNCLASSIFIED"));
    let endpoint = escape_html(
        field_string(value, &["endpoint_string", "endpoint_str", "path"]).unwrap_or("Unknown"),
    );
    let mut output = format!(
        "<h1>EQP Report: {eid}</h1><h2>Endpoint</h2><dl><dt>CRUD</dt><dd>{crud}</dd><dt>EID</dt><dd>{eid}</dd><dt>Endpoint String</dt><dd><code>{endpoint}</code></dd></dl><h2>Tags per EQP</h2>"
    );
    if let Some(tags) = value.get("tags").and_then(Value::as_array).filter(|tags| !tags.is_empty()) {
        output.push_str("<ul>");
        for tag in tags {
            output.push_str(&format!("<li>{}</li>", escape_html(tag.as_str().unwrap_or("Unknown"))));
        }
        output.push_str("</ul>");
    } else {
        output.push_str("<p>No tags supplied.</p>");
    }
    output.push_str("<h2>QP data for EID</h2>");
    if let Some(qp_data) = value.get("qp_data").or_else(|| value.get("qps")) {
        output.push_str(&format!("<pre><code>{}</code></pre>", escape_html(&pretty_json(qp_data))));
    } else if let Some(count) = value.get("qpPairs").and_then(Value::as_u64) {
        output.push_str(&format!("<p>QP pairs: {count}</p>"));
    } else {
        output.push_str("<p>No QP data supplied.</p>");
    }
    output
}

fn render_index_html(value: &Value) -> String {
    let stats = escape_html(&pretty_json(value.get("stats").unwrap_or(&Value::Null)));
    let mut output = format!(
        "<h1>EQP Report Index</h1><h2>Stats</h2><pre><code>{stats}</code></pre><h2>Endpoints</h2><table><thead><tr><th>CRUD</th><th>EID</th><th>Endpoint String</th></tr></thead><tbody>"
    );
    if let Some(endpoints) = value.get("endpoints").and_then(Value::as_array) {
        for endpoint in endpoints {
            let crud = escape_html(field_string(endpoint, &["crud", "method"]).unwrap_or("UNCLASSIFIED"));
            let eid = escape_html(report_eid(endpoint).unwrap_or("Unknown"));
            let endpoint_string = escape_html(
                field_string(endpoint, &["endpoint_string", "endpoint_str", "path"])
                    .unwrap_or("Unknown"),
            );
            output.push_str(&format!("<tr><td>{crud}</td><td>{eid}</td><td><code>{endpoint_string}</code></td></tr>"));
        }
    }
    output.push_str("</tbody></table>");
    output
}

fn is_index_report(value: &Value) -> bool {
    value.get("stats").is_some() && value.get("endpoints").and_then(Value::as_array).is_some()
}

fn report_eid(value: &Value) -> Option<&str> {
    field_string(value, &["eid", "endpoint_id"])
}

fn field_string<'a>(value: &'a Value, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .find_map(|name| value.get(*name).and_then(Value::as_str))
}

fn pretty_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn escape_markdown_cell(input: &str) -> String {
    input.replace('|', "\\|").replace('\n', " ")
}

fn escape_html(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for character in input.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

fn wrap_lines(input: &str, maximum_characters: usize) -> Vec<String> {
    let mut wrapped = Vec::new();
    let width = maximum_characters.max(1);

    for source_line in input.lines() {
        let characters: Vec<char> = source_line.chars().collect();
        let mut remaining = characters.as_slice();

        while remaining.len() > width {
            let window = &remaining[..width];
            let split_at = window
                .iter()
                .rposition(|c| c.is_whitespace())
                .filter(|&pos| window[..pos].iter().any(|c| !c.is_whitespace()))
                .map(|pos| pos + 1)
                .unwrap_or(width);

            wrapped.push(remaining[..split_at].iter().collect());
            remaining = &remaining[split_at..];
        }

        wrapped.push(remaining.iter().collect());
    }

    wrapped
}

#[cfg(test)]
mod pdf_wrap_tests {
    use super::wrap_lines;

    #[test]
    fn wraps_at_whitespace_without_losing_characters() {
        let input = "alpha beta gamma";
        let lines = wrap_lines(input, 10);
        assert_eq!(lines, ["alpha ", "beta gamma"]);
        assert_eq!(lines.concat(), input);
    }

    #[test]
    fn preserves_json_indentation_and_blank_lines() {
        assert_eq!(wrap_lines("    key\n\n  value", 10), ["    key", "", "  value"]);
    }

    #[test]
    fn wraps_long_tokens_and_unicode_without_losing_characters() {
        let input = "abcdefghéijk";
        let lines = wrap_lines(input, 5);
        assert!(lines.iter().all(|line| line.chars().count() <= 5));
        assert_eq!(lines.concat(), input);
    }

    #[test]
    fn handles_zero_width_without_panicking() {
        assert_eq!(wrap_lines("ab", 0), ["a", "b"]);
    }
}

#[cfg(test)]
mod pdf_format_tests {
    use super::{pdf_lines, render_markdown, BuiltinFont};

    #[test]
    fn markdown_headings_have_distinct_font_sizes() {
        let lines = pdf_lines("# Report\n\n## Headers\nBody");
        assert_eq!(lines[0], ("Report".to_string(), BuiltinFont::CourierBold, 14.0));
        assert_eq!(lines[1].0, "");
        assert_eq!(lines[2], ("Headers".to_string(), BuiltinFont::CourierBold, 12.0));
        assert_eq!(lines[3], ("Body".to_string(), BuiltinFont::Courier, 9.0));
    }

    #[test]
    fn json_fences_are_hidden_but_json_content_is_preserved() {
        let input = r#"{"request_headers":{},"response_headers":{"example":"**literal** `text`"}}"#;
        let lines = pdf_lines(&render_markdown(input));
        let text = lines.into_iter().map(|line| line.0).collect::<Vec<_>>().join("\n");
        assert!(!text.contains("```json"));
        assert!(text.contains("\"request_headers\": {}"));
        assert!(text.contains("**literal** `text`"));
    }

    #[test]
    fn markdown_like_code_is_not_interpreted_as_a_heading() {
        let lines = pdf_lines("```json\n# literal\n- **CRUD:** literal\n```");
        assert_eq!(lines[0], ("# literal".to_string(), BuiltinFont::Courier, 9.0));
        assert_eq!(lines[1].0, "- **CRUD:** literal");
    }
}

/// Render an existing endpoint-segment RepoView takeout without rebuilding its
/// metadata or index. The takeout remains untouched.
pub fn export_takeout_pdf(
    takeout: &Path,
    output_filename: &str,
    output_root: &Path,
) -> Result<PathBuf, ConversionError> {
    use std::collections::BTreeMap;
    let meta_path = takeout.join("Tables-meta.md");
    if !fs::symlink_metadata(&meta_path)?.file_type().is_file() {
        return Err(ConversionError::InvalidInputData("Tables-meta.md must be a regular file".into()));
    }
    let meta = fs::read_to_string(meta_path)?;
    let eqp_root = takeout.join("globalEQPData");
    if !fs::symlink_metadata(&eqp_root)?.file_type().is_dir() {
        return Err(ConversionError::InvalidInputData("globalEQPData must be a directory".into()));
    }
    let mut tables = Vec::new();
    for entry in fs::read_dir(takeout)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !entry.file_type()?.is_file() { continue; }
        if let Some(number) = name.strip_prefix("Tables-").and_then(|s| s.strip_suffix(".md")).and_then(|s| s.parse::<usize>().ok()) {
            tables.push((number, name, fs::read_to_string(entry.path())?));
        }
    }
    tables.sort_by_key(|table| table.0);
    let mut pages = Vec::new();
    let mut targets = BTreeMap::new();
    let mut links = Vec::new();
    let mut endpoints = BTreeMap::new();
    targets.insert("Tables-meta.md".to_string(), (1, 595.0));
    append_takeout_table(&mut pages, &mut links, &mut endpoints, &meta, "Meta-index", true)?;
    for (_, name, markdown) in &tables {
        targets.insert(name.clone(), (pages.len() + 1, 595.0));
        append_takeout_table(&mut pages, &mut links, &mut endpoints, markdown, name, false)?;
    }
    // Keep the order of the index, including across page breaks.
    let mut ordered: Vec<_> = endpoints.into_iter().collect();
    ordered.sort_by_key(|(_, (page, row))| (*page, *row));
    for (eid, (index_page, _)) in ordered {
        validate_output_component(&eid)?;
        let start = pages.len();
        targets.insert(eid.clone(), (start + 1, 842.0));
        let folder = eqp_root.join(&eid);
        let mut files = Vec::new();
        if folder.exists() {
            if !fs::symlink_metadata(&folder)?.file_type().is_dir() {
                return Err(ConversionError::InvalidInputData(format!("not an EQP directory: {eid}")));
            }
            for entry in fs::read_dir(folder)? {
                let entry = entry?;
                if entry.file_type()?.is_file() { files.push(entry.path()); }
            }
        }
        files.sort();
        let mut markdown = format!("# {eid}\n\n");
        if files.is_empty() { markdown.push_str("No saved EQP files found.\n"); }
        for path in files {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let text = fs::read_to_string(&path)?;
            let text = serde_json::from_str::<Value>(&text).map(|v| pretty_json(&v)).unwrap_or(text);
            markdown.push_str(&format!("## {name}\n\n```json\n{text}\n```\n\n"));
        }
        append_markdown_pages(&mut pages, &markdown);
        for page in &mut pages[start..] {
            pdf_nav_text(&mut page.ops, "Back to index", 18.0, 12.0, 9.0, BuiltinFont::CourierBold, true);
            page.ops.push(pdf_jump(18.0, 12.0, 35.0, index_page, 595.0));
        }
    }
    for (source, x, y, width, target) in links {
        let (page, top) = targets.get(&target).copied().ok_or_else(|| ConversionError::InvalidInputData(format!("missing link target: {target}")))?;
        pages[source].ops.push(pdf_jump(x, y, width, page, top));
    }
    let output = prepare_output_path(output_filename, output_root, "PDF", "pdf")?;
    let bytes = PdfDocument::new("EDMS RepoView takeout").with_pages(pages).save(&PdfSaveOptions::default(), &mut Vec::new());
    fs::write(&output, bytes)?;
    Ok(output)
}

// Split the pipe-delimited tables produced by repoview_tables.rs, retaining
// escaped pipes in annotations and all empty cells.
fn takeout_cells(line: &str) -> Vec<String> {
    let mut cells = vec![String::new()];
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'|') {
            chars.next();
            cells.last_mut().unwrap().push('|');
        } else if c == '|' {
            cells.push(String::new());
        } else {
            cells.last_mut().unwrap().push(c);
        }
    }
    cells.into_iter().map(|s| s.trim().to_string()).collect()
}

// A4 landscape gives the nine-column index enough room. Every cell is
// wrapped independently, so one long annotation cannot shift other columns.
fn append_takeout_table(
    pages: &mut Vec<PdfPage>,
    links: &mut Vec<(usize, f32, f32, f32, String)>,
    endpoints: &mut std::collections::BTreeMap<String, (usize, usize)>,
    markdown: &str,
    title: &str,
    meta: bool,
) -> Result<(), ConversionError> {
    let mut lines: Vec<(String, BuiltinFont, f32, Option<(String, usize, usize)>)> = Vec::new();
    let mut widths = Vec::new();
    let mut eid_column = None;
    let mut saw_eid = false;
    for source in markdown.lines() {
        if meta && source == "# Tables-meta" { continue; }
        if !source.trim_start().starts_with('|') {
            widths.clear();
            if source.is_empty() { lines.push((String::new(), BuiltinFont::Courier, 9.0, None)); }
            for (text, font, size) in pdf_lines(source) { lines.push((text, font, size, None)); }
            continue;
        }
        let cells = takeout_cells(source);
        let header = widths.is_empty();
        if header {
            if cells.len() > 12 { return Err(ConversionError::InvalidInputData("too many index columns".into())); }
            widths = match cells.len() {
                9 => vec![12, 10, 25, 17, 5, 29, 11, 19, 19],
                4 => vec![25, 48, 48, 10],
                n => vec![150 / n - 2; n],
            };
            eid_column = cells.iter().position(|cell| cell.eq_ignore_ascii_case("EID"));
            saw_eid |= eid_column.is_some();
        }
        if cells.len() != widths.len() { return Err(ConversionError::InvalidInputData(format!("invalid table row: {source}"))); }
        let separator = cells.iter().all(|c| !c.is_empty() && c.chars().all(|c| c == '-' || c == ':'));
        let wrapped: Vec<Vec<String>> = cells.iter().zip(&widths).map(|(cell, &width)| {
            if separator { vec!["-".repeat(width)] } else if cell.is_empty() { vec![String::new()] } else { wrap_lines(cell, width) }
        }).collect();
        let rows = wrapped.iter().map(Vec::len).max().unwrap_or(1);
        let target_column = if header || separator { None } else if meta && cells[0].starts_with("Tables-") && cells[0].ends_with(".md") { Some(0) } else if !meta { eid_column } else { None };
        for row in 0..rows {
            let text = wrapped.iter().zip(&widths).map(|(cell, &width)| format!("{:<width$}", cell.get(row).map(String::as_str).unwrap_or(""))).collect::<Vec<_>>().join("  ");
            let link = target_column.filter(|_| row == 0).map(|col| (cells[col].clone(), widths[..col].iter().sum::<usize>() + 2 * col, widths[col]));
            lines.push((text, if header { BuiltinFont::CourierBold } else { BuiltinFont::Courier }, 8.0, link));
        }
        if !separator { lines.push((String::new(), BuiltinFont::Courier, 8.0, None)); }
    }
    if !meta && !saw_eid { return Err(ConversionError::InvalidInputData("PDF takeout requires Endpoint Segments tables with an EID column".into())); }
    if lines.is_empty() { lines.push(("No index rows.".into(), BuiltinFont::Courier, 9.0, None)); }
    for chunk in lines.chunks(42) {
        let source_page = pages.len();
        let mut ops = Vec::new();
        pdf_nav_text(&mut ops, title, 9.0, 198.0, 13.0, BuiltinFont::CourierBold, false);
        for (row, (text, font, size, target)) in chunk.iter().enumerate() {
            let y = 187.0 - row as f32 * 4.0;
            if let Some((target, column, width)) = target {
                let cell_width = 4.8 * 25.4 / 72.0;
                let x = 9.0 + *column as f32 * cell_width;
                let width_mm = *width as f32 * cell_width;
                let before: String = text.chars().take(*column).collect();
                let cell: String = text.chars().skip(*column).take(*width).collect();
                let after: String = text.chars().skip(*column + *width).collect();
                pdf_nav_text(&mut ops, &before, 9.0, y, *size, *font, false);
                pdf_nav_text(&mut ops, &cell, x, y, *size, *font, true);
                pdf_nav_text(&mut ops, &after, x + width_mm, y, *size, *font, false);
                links.push((source_page, x, y, width_mm, target.clone()));
                if !meta { endpoints.entry(target.clone()).or_insert((source_page + 1, row)); }
            } else {
                pdf_nav_text(&mut ops, text, 9.0, y, *size, *font, false);
            }
        }
        if !meta {
            pdf_nav_text(&mut ops, "Back to meta-index", 9.0, 9.0, 9.0, BuiltinFont::CourierBold, true);
            links.push((source_page, 9.0, 9.0, 40.0, "Tables-meta.md".to_string()));
        }
        pages.push(PdfPage::new(Mm(297.0), Mm(210.0), ops));
    }
    Ok(())
}

fn pdf_nav_text(ops: &mut Vec<Op>, text: &str, x: f32, y: f32, size: f32, font: BuiltinFont, link: bool) {
    use printpdf::{Color, Rgb};
    ops.extend([
        Op::StartTextSection,
        Op::SetTextCursor { pos: Point::new(Mm(x), Mm(y)) },
        Op::SetFont { font: PdfFontHandle::Builtin(font), size: Pt(size) },
        Op::SetFillColor { col: Color::Rgb(Rgb { r: 0.0, g: if link { 0.25 } else { 0.0 }, b: if link { 0.75 } else { 0.0 }, icc_profile: None }) },
        Op::ShowText { items: vec![TextItem::Text(text.to_string())] },
        Op::EndTextSection,
    ]);
}

fn pdf_jump(x: f32, y: f32, width: f32, page: usize, top: f32) -> Op {
    use printpdf::{Actions, ColorArray, Destination, LinkAnnotation, Rect};
    let pt = |mm: f32| Pt(mm * 72.0 / 25.4);
    Op::LinkAnnotation { link: LinkAnnotation::new(
        Rect::from_xywh(pt(x), pt(y - 1.0), pt(width), pt(4.0)),
        Actions::go_to(Destination::Xyz { page: page as _, left: None, top: Some(top), zoom: None }),
        None, Some(ColorArray::Rgb([0.0, 0.25, 0.75])), None,
    ) }
}

#[cfg(test)]
mod pdf_takeout_tests {
    use super::*;

    #[test]
    fn keeps_escaped_pipes_and_empty_cells() {
        assert_eq!(takeout_cells(r"| E0042-AAA | a \| b | |"), ["E0042-AAA", "a | b", ""]);
    }

    #[test]
    fn index_links_follow_pagination() {
        let mut markdown = String::from("| EID | Annotation |\n|---|---|\n");
        for number in 0..60 { markdown.push_str(&format!("| E{number:04}-AAA | Example |\n")); }
        let mut pages = Vec::new();
        let mut links = Vec::new();
        let mut endpoints = std::collections::BTreeMap::new();
        append_takeout_table(&mut pages, &mut links, &mut endpoints, &markdown, "Index", false).unwrap();
        assert!(pages.len() > 1);
        assert_eq!(endpoints.len(), 60);
        assert!(endpoints["E0059-AAA"].0 > endpoints["E0000-AAA"].0);
        assert_eq!(links.iter().filter(|link| link.4.starts_with('E')).count(), 60);
    }

    #[test]
    fn trailing_blank_lines_do_not_create_an_extra_page() {
        let markdown = format!("{}\n\n", "content\n".repeat(PDF_LINES_PER_PAGE));
        let mut pages = Vec::new();
        append_markdown_pages(&mut pages, &markdown);
        assert_eq!(pages.len(), 1);
    }

    #[test]
    fn renders_takeout_from_existing_files() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("globalEQPData/E0042-AAA");
        fs::create_dir_all(&data).unwrap();
        fs::write(root.path().join("Tables-meta.md"), "# Tables-meta\n\n| File | Count |\n|---|---|\n| Tables-001.md | 1 |\n").unwrap();
        fs::write(root.path().join("Tables-001.md"), "| EID | CRUD Type | Endpoint | Query Parameter | QP Count | Annotation | Data Size | Created | Updated |\n|---|---|---|---|---|---|---|---|---|\n| E0042-AAA | GET | /get | - | 1 | Echo | 1 KB | - | - |\n").unwrap();
        fs::write(data.join("E0042-AAA-headers-1.json"), r#"{"request_headers":{},"response_headers":{"server":"cloudflare"}}"#).unwrap();
        let output = export_takeout_pdf(root.path(), "sample", root.path()).unwrap();
        assert!(fs::read(output).unwrap().starts_with(b"%PDF-"));
    }
}
