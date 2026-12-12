use std::cmp::Reverse;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use glob::Pattern;
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TextFilePayload {
    #[serde(rename = "filePath")]
    pub file_path: String,
    pub content: String,
    #[serde(rename = "numLines")]
    pub num_lines: usize,
    #[serde(rename = "startLine")]
    pub start_line: usize,
    #[serde(rename = "totalLines")]
    pub total_lines: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadFileOutput {
    #[serde(rename = "type")]
    pub kind: String,
    pub file: TextFilePayload,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StructuredPatchHunk {
    #[serde(rename = "oldStart")]
    pub old_start: usize,
    #[serde(rename = "oldLines")]
    pub old_lines: usize,
    #[serde(rename = "newStart")]
    pub new_start: usize,
    #[serde(rename = "newLines")]
    pub new_lines: usize,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WriteFileOutput {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "filePath")]
    pub file_path: String,
    pub content: String,
    #[serde(rename = "structuredPatch")]
    pub structured_patch: Vec<StructuredPatchHunk>,
    #[serde(rename = "originalFile")]
    pub original_file: Option<String>,
    #[serde(rename = "gitDiff")]
    pub git_diff: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditFileOutput {
    #[serde(rename = "filePath")]
    pub file_path: String,
    #[serde(rename = "oldString")]
    pub old_string: String,
    #[serde(rename = "newString")]
    pub new_string: String,
    #[serde(rename = "originalFile")]
    pub original_file: String,
    #[serde(rename = "structuredPatch")]
    pub structured_patch: Vec<StructuredPatchHunk>,
    #[serde(rename = "userModified")]
    pub user_modified: bool,
    #[serde(rename = "replaceAll")]
    pub replace_all: bool,
    #[serde(rename = "gitDiff")]
    pub git_diff: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GlobSearchOutput {
    #[serde(rename = "durationMs")]
    pub duration_ms: u128,
    #[serde(rename = "numFiles")]
    pub num_files: usize,
    pub filenames: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrepSearchInput {
    pub pattern: String,
    pub path: Option<String>,
    pub glob: Option<String>,
    #[serde(rename = "output_mode")]
    pub output_mode: Option<String>,
    #[serde(rename = "-B")]
    pub before: Option<usize>,
    #[serde(rename = "-A")]
    pub after: Option<usize>,
    #[serde(rename = "-C")]
    pub context_short: Option<usize>,
    pub context: Option<usize>,
    #[serde(rename = "-n")]
    pub line_numbers: Option<bool>,
    #[serde(rename = "-i")]
    pub case_insensitive: Option<bool>,
    #[serde(rename = "type")]
    pub file_type: Option<String>,
    pub head_limit: Option<usize>,
    pub offset: Option<usize>,
    pub multiline: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrepSearchOutput {
    pub mode: Option<String>,
    #[serde(rename = "numFiles")]
    pub num_files: usize,
    pub filenames: Vec<String>,
    pub content: Option<String>,
    #[serde(rename = "numLines")]
    pub num_lines: Option<usize>,
    #[serde(rename = "numMatches")]
    pub num_matches: Option<usize>,
    #[serde(rename = "appliedLimit")]
    pub applied_limit: Option<usize>,
    #[serde(rename = "appliedOffset")]
    pub applied_offset: Option<usize>,
}

pub fn read_file(
    path: &str,
    offset: Option<usize>,
    limit: Option<usize>,
) -> io::Result<ReadFileOutput> {
    let absolute_path = normalize_path(path)?;
    let content = fs::read_to_string(&absolute_path)?;
    let lines: Vec<&str> = content.lines().collect();
    let start_index = offset.unwrap_or(0).min(lines.len());
    let end_index = limit.map_or(lines.len(), |limit| {
        start_index.saturating_add(limit).min(lines.len())
    });
    let selected = lines[start_index..end_index].join("\n");

    Ok(ReadFileOutput {
        kind: String::from("text"),
        file: TextFilePayload {
            file_path: absolute_path.to_string_lossy().into_owned(),
            content: selected,
            num_lines: end_index.saturating_sub(start_index),
            start_line: start_index.saturating_add(1),
            total_lines: lines.len(),
        },
    })
}

pub fn write_file(path: &str, content: &str) -> io::Result<WriteFileOutput> {
    let absolute_path = normalize_path_allow_missing(path)?;
    let original_file = fs::read_to_string(&absolute_path).ok();
    if let Some(parent) = absolute_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&absolute_path, content)?;

    Ok(WriteFileOutput {
        kind: if original_file.is_some() {
            String::from("update")
        } else {
            String::from("create")
        },
        file_path: absolute_path.to_string_lossy().into_owned(),
        content: content.to_owned(),
        structured_patch: make_patch(original_file.as_deref().unwrap_or(""), content),
        original_file,
        git_diff: None,
    })
}

pub fn edit_file(
    path: &str,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
) -> io::Result<EditFileOutput> {
    let absolute_path = normalize_path(path)?;
    let original_file = fs::read_to_string(&absolute_path)?;
    if old_string == new_string {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "old_string and new_string must differ",
        ));
    }
    if !original_file.contains(old_string) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "old_string not found in file",
        ));
    }

    let updated = if replace_all {
        original_file.replace(old_string, new_string)
    } else {
        original_file.replacen(old_string, new_string, 1)
    };
    fs::write(&absolute_path, &updated)?;

    Ok(EditFileOutput {
        file_path: absolute_path.to_string_lossy().into_owned(),
        old_string: old_string.to_owned(),
        new_string: new_string.to_owned(),
        original_file: original_file.clone(),
        structured_patch: make_patch(&original_file, &updated),
        user_modified: false,
        replace_all,
        git_diff: None,
    })
}

pub fn glob_search(pattern: &str, path: Option<&str>) -> io::Result<GlobSearchOutput> {
    let started = Instant::now();
    let base_dir = path
        .map(normalize_path)
        .transpose()?
        .unwrap_or(std::env::current_dir()?);
    let search_pattern = if Path::new(pattern).is_absolute() {
        pattern.to_owned()
    } else {
        base_dir.join(pattern).to_string_lossy().into_owned()
    };

    let mut matches = Vec::new();
    let entries = glob::glob(&search_pattern)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;
    for entry in entries.flatten() {
        if entry.is_file() {
            matches.push(entry);
        }
    }

    matches.sort_by_key(|path| {
        fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .map(Reverse)
    });

    let truncated = matches.len() > 100;
    let filenames = matches
        .into_iter()
        .take(100)
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>();

    Ok(GlobSearchOutput {
        duration_ms: started.elapsed().as_millis(),
        num_files: filenames.len(),
        filenames,
        truncated,
    })
}

pub fn grep_search(input: &GrepSearchInput) -> io::Result<GrepSearchOutput> {
    let base_path = input
        .path
        .as_deref()
        .map_or_else(std::env::current_dir, normalize_path)?;

    let multiline = input.multiline.unwrap_or(false);
    let regex = RegexBuilder::new(&input.pattern)
        .case_insensitive(input.case_insensitive.unwrap_or(false))
        .dot_matches_new_line(multiline)
        .build()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;

    let glob_filter = input
        .glob
        .as_deref()
        .map(Pattern::new)
        .transpose()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;
    let file_type = input.file_type.as_deref();
    let output_mode = input.output_mode.as_deref().unwrap_or("files_with_matches");
    let context = input.context.or(input.context_short).unwrap_or(0);
    let before = input.before.unwrap_or(context);
    let after = input.after.unwrap_or(context);
    let show_content = output_mode == "content";
    let limit = match input.head_limit.unwrap_or(250) {
        0 => usize::MAX,
        limit => limit,
    };
    let offset = input.offset.unwrap_or(0);
    let mut skip_lines = offset;
    let mut applied_limit = None;
    let mut filenames = Vec::new();
    let mut content_lines = Vec::new();
    let mut total_matches = 0usize;

    for file_path in collect_search_files(&base_path)? {
        if !matches_optional_filters(&file_path, glob_filter.as_ref(), file_type) {
            continue;
        }

        let Ok(file_contents) = fs::read_to_string(&file_path) else {
            continue;
        };

        if output_mode == "count" {
            let count = count_matches(&regex, &file_contents, multiline);
            if count > 0 {
                filenames.push(file_path.to_string_lossy().into_owned());
                total_matches += count;
            }
            continue;
        }

        let mut matches = matching_line_ranges(&regex, &file_contents, multiline).peekable();
        if matches.peek().is_none() {
            continue;
        }

        let path = file_path.to_string_lossy();
        filenames.push(path.to_string());
        if !show_content || applied_limit.is_some() {
            continue;
        }

        // Advance a single cursor through the context windows so overlaps are emitted once.
        // An empty file can still satisfy a whole-file anchor at byte zero.
        let mut lines = file_contents
            .lines()
            .chain(file_contents.is_empty().then_some(""))
            .enumerate()
            .peekable();
        'matches: for (first, last) in matches {
            let start = first.saturating_sub(before);
            let end = last.saturating_add(after);
            while let Some((current, line)) = lines.next_if(|(number, _)| *number <= end) {
                if current < start {
                    continue;
                }
                if skip_lines > 0 {
                    skip_lines -= 1;
                    continue;
                }
                if content_lines.len() == limit {
                    applied_limit = Some(limit);
                    break 'matches;
                }
                content_lines.push(if input.line_numbers.unwrap_or(true) {
                    format!("{path}:{}:{line}", current + 1)
                } else {
                    format!("{path}:{line}")
                });
            }
        }
    }

    // Filenames and content use the same page parameters but count different items.
    let filenames = filenames.into_iter().skip(offset);
    if !show_content && filenames.len() > limit {
        applied_limit = Some(limit);
    }
    let filenames: Vec<_> = filenames.take(limit).collect();
    Ok(GrepSearchOutput {
        num_files: filenames.len(),
        filenames,
        content: show_content.then(|| content_lines.join("\n")),
        num_lines: show_content.then_some(content_lines.len()),
        num_matches: (output_mode == "count").then_some(total_matches),
        mode: Some(output_mode.to_owned()),
        applied_limit,
        applied_offset: (offset > 0).then_some(offset),
    })
}

/// Inclusive, zero-based line ranges in source order.
fn matching_line_ranges<'a>(
    regex: &'a regex::Regex,
    contents: &'a str,
    multiline: bool,
) -> impl Iterator<Item = (usize, usize)> + 'a {
    let mut lines = contents.lines().enumerate();
    let mut spans = multiline.then(|| regex.find_iter(contents));
    let (mut cursor, mut line) = (0, 0);
    std::iter::from_fn(move || {
        let Some(spans) = &mut spans else {
            return lines
                .find(|(_, text)| regex.is_match(text))
                .map(|(i, _)| (i, i));
        };

        // Regex spans are non-overlapping. Scan each byte at most once to locate them.
        let span = spans.next()?;
        line += contents[cursor..span.start()].matches('\n').count();
        // str::lines doesn't synthesize another line after a final terminator.
        // Associate a zero-width EOF hit with the last physical line.
        if span.start() == contents.len() && contents.ends_with('\n') {
            return Some((line - 1, line - 1));
        }
        let first = line;
        line += span.as_str().matches('\n').count();
        cursor = span.end();
        // A consumed newline belongs to the line it terminates.
        let last = line - usize::from(span.as_str().ends_with('\n'));
        Some((first, last))
    })
}

fn count_matches(regex: &regex::Regex, contents: &str, multiline: bool) -> usize {
    if multiline {
        return regex.find_iter(contents).count();
    }
    contents
        .lines()
        .map(|line| regex.find_iter(line).count())
        .sum()
}

fn collect_search_files(base_path: &Path) -> io::Result<Vec<PathBuf>> {
    if base_path.is_file() {
        return Ok(vec![base_path.to_path_buf()]);
    }

    let mut files = Vec::new();
    // Each page is a fresh walk. Directory iteration order varies by filesystem.
    for entry in WalkDir::new(base_path).sort_by_file_name() {
        let entry = entry.map_err(|error| io::Error::other(error.to_string()))?;
        if entry.file_type().is_file() {
            files.push(entry.path().to_path_buf());
        }
    }
    Ok(files)
}

fn matches_optional_filters(
    path: &Path,
    glob_filter: Option<&Pattern>,
    file_type: Option<&str>,
) -> bool {
    if let Some(glob_filter) = glob_filter {
        let path_string = path.to_string_lossy();
        if !glob_filter.matches(&path_string) && !glob_filter.matches_path(path) {
            return false;
        }
    }

    if let Some(file_type) = file_type {
        let extension = path.extension().and_then(|extension| extension.to_str());
        if extension != Some(file_type) {
            return false;
        }
    }

    true
}

fn make_patch(original: &str, updated: &str) -> Vec<StructuredPatchHunk> {
    let mut lines = Vec::new();
    for line in original.lines() {
        lines.push(format!("-{line}"));
    }
    for line in updated.lines() {
        lines.push(format!("+{line}"));
    }

    vec![StructuredPatchHunk {
        old_start: 1,
        old_lines: original.lines().count(),
        new_start: 1,
        new_lines: updated.lines().count(),
        lines,
    }]
}

fn normalize_path(path: &str) -> io::Result<PathBuf> {
    let candidate = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        std::env::current_dir()?.join(path)
    };
    candidate.canonicalize()
}

fn normalize_path_allow_missing(path: &str) -> io::Result<PathBuf> {
    let candidate = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        std::env::current_dir()?.join(path)
    };

    if let Ok(canonical) = candidate.canonicalize() {
        return Ok(canonical);
    }

    if let Some(parent) = candidate.parent() {
        let canonical_parent = parent
            .canonicalize()
            .unwrap_or_else(|_| parent.to_path_buf());
        if let Some(name) = candidate.file_name() {
            return Ok(canonical_parent.join(name));
        }
    }

    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{edit_file, glob_search, grep_search, read_file, write_file, GrepSearchInput};

    fn temp_path(name: &str) -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time should move forward")
            .as_nanos();
        std::env::temp_dir().join(format!("clawd-native-{name}-{unique}"))
    }

    #[test]
    fn reads_and_writes_files() {
        let path = temp_path("read-write.txt");
        let write_output = write_file(path.to_string_lossy().as_ref(), "one\ntwo\nthree")
            .expect("write should succeed");
        assert_eq!(write_output.kind, "create");

        let read_output = read_file(path.to_string_lossy().as_ref(), Some(1), Some(1))
            .expect("read should succeed");
        assert_eq!(read_output.file.content, "two");
    }

    #[test]
    fn edits_file_contents() {
        let path = temp_path("edit.txt");
        write_file(path.to_string_lossy().as_ref(), "alpha beta alpha")
            .expect("initial write should succeed");
        let output = edit_file(path.to_string_lossy().as_ref(), "alpha", "omega", true)
            .expect("edit should succeed");
        assert!(output.replace_all);
    }

    #[test]
    fn globs_and_greps_directory() {
        let dir = temp_path("search-dir");
        std::fs::create_dir_all(&dir).expect("directory should be created");
        let file = dir.join("demo.rs");
        write_file(
            file.to_string_lossy().as_ref(),
            "fn main() {\n println!(\"hello\");\n}\n",
        )
        .expect("file write should succeed");

        let globbed = glob_search("**/*.rs", Some(dir.to_string_lossy().as_ref()))
            .expect("glob should succeed");
        assert_eq!(globbed.num_files, 1);

        let grep_output = grep_search(&GrepSearchInput {
            pattern: String::from("hello"),
            path: Some(dir.to_string_lossy().into_owned()),
            glob: Some(String::from("**/*.rs")),
            output_mode: Some(String::from("content")),
            before: None,
            after: None,
            context_short: None,
            context: None,
            line_numbers: Some(true),
            case_insensitive: Some(false),
            file_type: None,
            head_limit: Some(10),
            offset: Some(0),
            multiline: Some(false),
        })
        .expect("grep should succeed");
        assert!(grep_output.content.unwrap_or_default().contains("hello"));
    }

    #[test]
    fn grep_pages_overlapping_context_in_source_order() {
        let path = temp_path("grep-context");
        std::fs::write(&path, "before\nhit\nhit\nafter\ngap\nlast\nhit\n").unwrap();
        let mut input: GrepSearchInput = serde_json::from_value(serde_json::json!({
            "pattern": "hit", "path": path, "output_mode": "content",
            "-C": 1, "offset": 2, "head_limit": 3
        }))
        .unwrap();
        let file = path.canonicalize().unwrap();
        let file = file.display();
        let page = grep_search(&input).unwrap();
        assert_eq!(
            page.content.unwrap(),
            format!("{file}:3:hit\n{file}:4:after\n{file}:6:last")
        );
        assert_eq!(page.applied_limit, Some(3));
        assert_eq!(page.applied_offset, Some(2));

        input.offset = Some(3);
        let tail = grep_search(&input).unwrap();
        assert_eq!(
            tail.content.unwrap(),
            format!("{file}:4:after\n{file}:6:last\n{file}:7:hit")
        );
        assert_eq!(tail.applied_limit, None);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn grep_pages_filenames_and_context_independently_across_files() {
        let dir = temp_path("grep-files");
        std::fs::create_dir(&dir).unwrap();
        for name in ["a", "b"] {
            std::fs::write(dir.join(name), "hit hit\r\n\r\nhit é\r\nexcluded").unwrap();
        }
        let mut input: GrepSearchInput = serde_json::from_value(serde_json::json!({
            "pattern": "hit", "path": dir, "-C": 1, "-A": 0, "-n": false
        }))
        .unwrap();
        // File and content pages should traverse the same matches.
        let files = grep_search(&input).unwrap().filenames;
        assert_eq!(files.len(), 2);
        let (first, second) = (&files[0], &files[1]);

        input.output_mode = Some("content".into());
        input.offset = Some(1);
        input.head_limit = Some(3);
        let page = grep_search(&input).unwrap();
        assert_eq!(page.filenames, files[1..]);
        assert_eq!(page.num_lines, Some(3));
        assert_eq!(page.applied_limit, Some(3));
        assert_eq!(
            page.content.unwrap(),
            format!("{first}:\n{first}:hit é\n{second}:hit hit")
        );

        input.output_mode = Some("count".into());
        input.offset = None;
        input.head_limit = Some(1);
        let counts = grep_search(&input).unwrap();
        assert_eq!(counts.filenames, files[..1]);
        assert_eq!(counts.applied_limit, Some(1));
        assert_eq!(counts.num_matches, Some(6));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn grep_content_page_crosses_files_in_stable_path_order() {
        let dir = temp_path("grep-page-order");
        std::fs::create_dir(&dir).unwrap();
        // Creation order must not determine which context lines land on a page.
        let last = dir.join("z.md");
        let first = dir.join("a.md");
        std::fs::write(&last, "start\r\nhit\r\nend\r\n").unwrap();
        std::fs::write(&first, "hit\nhit\nlast\n").unwrap();
        let mut input: GrepSearchInput = serde_json::from_value(serde_json::json!({
            "pattern": "hit", "path": dir, "output_mode": "content",
            "-n": false, "-C": 1, "offset": 2, "head_limit": 2
        }))
        .unwrap();
        let page = grep_search(&input).unwrap();
        let a = first.canonicalize().unwrap();
        let z = last.canonicalize().unwrap();
        assert_eq!(
            page.content.unwrap(),
            format!("{}:last\n{}:start", a.display(), z.display())
        );
        assert_eq!(page.num_lines, Some(2));
        assert_eq!(page.applied_limit, Some(2));
        input.offset = Some(4);
        let tail = grep_search(&input).unwrap();
        assert_eq!(
            tail.content.unwrap(),
            format!("{0}:hit\n{0}:end", z.display())
        );
        assert_eq!(tail.applied_limit, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn grep_pages_follow_a_stable_order_across_directories_and_filters() {
        let dir = temp_path("grep-order");
        std::fs::create_dir_all(dir.join("mid")).unwrap();
        for name in ["z.rs", "mid/b.rs", "mid/a.rs", "a.rs", "first.txt"] {
            std::fs::write(dir.join(name), "hit").unwrap();
        }
        let mut input: GrepSearchInput = serde_json::from_value(serde_json::json!({
            "pattern": "hit", "path": dir, "type": "rs", "head_limit": 2,
            "output_mode": "content"
        }))
        .unwrap();
        let root = dir.canonicalize().unwrap();
        for (offset, names) in [(0, ["a.rs", "mid/a.rs"]), (2, ["mid/b.rs", "z.rs"])] {
            input.offset = Some(offset);
            let page = grep_search(&input).unwrap();
            let paths = names.map(|name| root.join(name).display().to_string());
            assert_eq!(page.filenames, paths);
            assert_eq!(page.applied_limit, (offset == 0).then_some(2));
            assert_eq!(
                page.content.unwrap(),
                paths.map(|path| format!("{path}:1:hit")).join("\n")
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn grep_count_respects_line_boundaries_unless_multiline_is_enabled() {
        let path = temp_path("grep-count");
        std::fs::write(&path, "start\r\nhit\r\nhit\nend").unwrap();
        let mut input: GrepSearchInput = serde_json::from_value(serde_json::json!({
            "pattern": "^hit$", "path": path, "output_mode": "count"
        }))
        .unwrap();
        let counts = grep_search(&input).unwrap();
        assert_eq!(counts.num_matches, Some(2));
        assert_eq!(counts.num_files, 1);

        input.pattern = "hit\\nend".into();
        assert_eq!(grep_search(&input).unwrap().num_matches, Some(0));
        input.multiline = Some(true);
        assert_eq!(grep_search(&input).unwrap().num_matches, Some(1));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn grep_multiline_uses_whole_file_matches_in_every_mode() {
        let path = temp_path("grep-multiline");
        std::fs::write(&path, "before\r\nécho\r\nend\nafter\n").unwrap();
        let mut input: GrepSearchInput = serde_json::from_value(serde_json::json!({
            "pattern": "écho.*end", "path": path, "multiline": true
        }))
        .unwrap();
        let file = path.canonicalize().unwrap();
        let file = file.display();
        assert_eq!(grep_search(&input).unwrap().filenames, [file.to_string()]);

        input.output_mode = Some("content".into());
        let page = grep_search(&input).unwrap();
        assert_eq!(
            page.content.unwrap(),
            format!("{file}:2:écho\n{file}:3:end")
        );
        assert_eq!(page.num_lines, Some(2));

        input.output_mode = Some("count".into());
        assert_eq!(grep_search(&input).unwrap().num_matches, Some(1));

        input.pattern = "^end$".into();
        for mode in ["count", "files_with_matches", "content"] {
            input.output_mode = Some(mode.into());
            assert_eq!(grep_search(&input).unwrap().num_files, 0, "{mode}");
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn grep_multiline_can_display_a_zero_width_match_at_eof() {
        let path = temp_path("grep-multiline-eof");
        let mut input: GrepSearchInput = serde_json::from_value(serde_json::json!({
            "pattern": r"\z", "path": path, "multiline": true
        }))
        .unwrap();
        for (contents, expected) in [
            ("one\nécho\r\n", "2:écho"),
            ("one\nécho", "2:écho"),
            ("one\n\n", "2:"),
            ("", "1:"),
        ] {
            std::fs::write(&path, contents).unwrap();
            let file = path.canonicalize().unwrap();
            input.output_mode = Some("count".into());
            assert_eq!(grep_search(&input).unwrap().num_matches, Some(1));
            input.output_mode = Some("content".into());
            let result = grep_search(&input).unwrap();
            assert_eq!(result.num_files, 1);
            assert_eq!(result.num_lines, Some(1), "{contents:?}");
            assert_eq!(
                result.content.unwrap(),
                format!("{}:{expected}", file.display())
            );
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn grep_multiline_pages_overlapping_context_and_excludes_the_next_line() {
        let path = temp_path("grep-multiline-page");
        std::fs::write(&path, "before\nhit\none\nhit\ntwo\nafter\nexcluded").unwrap();
        let mut input: GrepSearchInput = serde_json::from_value(serde_json::json!({
            "pattern": "hit\\n\\w+\\n", "path": path, "multiline": true,
            "output_mode": "content", "-C": 1, "offset": 2, "head_limit": 3
        }))
        .unwrap();
        let file = path.canonicalize().unwrap();
        let file = file.display();
        let page = grep_search(&input).unwrap();
        assert_eq!(
            page.content.unwrap(),
            format!("{file}:3:one\n{file}:4:hit\n{file}:5:two")
        );
        assert_eq!(page.applied_limit, Some(3));
        input.offset = Some(5);
        let tail = grep_search(&input).unwrap();
        assert_eq!(tail.content.unwrap(), format!("{file}:6:after"));
        assert_eq!(tail.applied_limit, None);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn grep_distinguishes_default_unlimited_and_exhausted_pages() {
        let path = temp_path("grep-limit");
        std::fs::write(&path, "hit\n".repeat(251)).unwrap();
        let mut input: GrepSearchInput = serde_json::from_value(serde_json::json!({
            "pattern": "hit", "path": path, "output_mode": "content"
        }))
        .unwrap();
        let page = grep_search(&input).unwrap();
        assert_eq!(page.num_lines, Some(250));
        assert_eq!(page.applied_limit, Some(250));

        input.head_limit = Some(0);
        let all = grep_search(&input).unwrap();
        assert_eq!(all.num_lines, Some(251));
        assert_eq!(all.applied_limit, None);

        input.offset = Some(usize::MAX);
        let empty = grep_search(&input).unwrap();
        assert_eq!(empty.num_files, 0);
        assert_eq!(empty.content.as_deref(), Some(""));
        assert_eq!(empty.num_lines, Some(0));
        assert_eq!(empty.applied_limit, None);
        assert_eq!(empty.applied_offset, Some(usize::MAX));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn grep_clamps_large_context_to_file_end() {
        let path = temp_path("grep-large-context");
        std::fs::write(&path, "before\nhit\nafter\n").unwrap();
        let input = serde_json::from_value(serde_json::json!({
            "pattern": "hit", "path": path, "output_mode": "content", "-A": usize::MAX
        }))
        .unwrap();
        let output = grep_search(&input).unwrap();
        assert_eq!(output.num_lines, Some(2));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn rejects_missing_reads_and_invalid_edits() {
        let missing = temp_path("missing.txt");
        let read_error = read_file(missing.to_string_lossy().as_ref(), None, None)
            .expect_err("missing file should fail");
        assert_eq!(read_error.kind(), std::io::ErrorKind::NotFound);

        let path = temp_path("edit-errors.txt");
        let path_str = path.to_string_lossy();
        write_file(path_str.as_ref(), "alpha beta alpha").expect("seed file");

        let identical = edit_file(path_str.as_ref(), "alpha", "alpha", false)
            .expect_err("identical replacement should fail");
        assert_eq!(identical.kind(), std::io::ErrorKind::InvalidInput);
        assert!(identical.to_string().contains("must differ"));

        let absent = edit_file(path_str.as_ref(), "missing", "x", false)
            .expect_err("unknown old_string should fail");
        assert_eq!(absent.kind(), std::io::ErrorKind::NotFound);

        let once = edit_file(path_str.as_ref(), "alpha", "omega", false).expect("first edit");
        assert!(!once.replace_all);
        assert_eq!(
            std::fs::read_to_string(&path).expect("read edited file"),
            "omega beta alpha"
        );

        let updated = write_file(path_str.as_ref(), "rewritten").expect("update");
        assert_eq!(updated.kind, "update");
        assert_eq!(updated.original_file.as_deref(), Some("omega beta alpha"));
        let _ = std::fs::remove_file(path);
    }
}
