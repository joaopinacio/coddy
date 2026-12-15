use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hunk {
    start: u32,
    len: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffIndex {
    files: HashMap<String, Vec<Hunk>>,
}

impl DiffIndex {
    pub fn parse(diff: &str) -> Self {
        let mut files: HashMap<String, Vec<Hunk>> = HashMap::new();
        let mut path: Option<String> = None;
        let (mut old_left, mut new_left) = (0_u32, 0_u32);
        for line in diff.lines() {
            if old_left > 0 || new_left > 0 {
                match line.as_bytes().first() {
                    Some(b'-') => old_left = old_left.saturating_sub(1),
                    Some(b'+') => new_left = new_left.saturating_sub(1),
                    Some(b'\\') => {}
                    _ => {
                        old_left = old_left.saturating_sub(1);
                        new_left = new_left.saturating_sub(1);
                    }
                }
                continue;
            }
            if line.starts_with("diff --git ") {
                path = None;
            } else if let Some(rest) = line.strip_prefix("+++ ") {
                path = new_path(rest);
            } else if let Some(header) = line.strip_prefix("@@ ") {
                let Some((old_len, start, new_len)) = hunk_header(header) else {
                    continue;
                };
                old_left = old_len;
                new_left = new_len;
                if let (Some(file), true) = (&path, new_len > 0) {
                    files.entry(file.clone()).or_default().push(Hunk {
                        start,
                        len: new_len,
                    });
                }
            }
        }
        Self { files }
    }

    pub fn covers(&self, file: &str, first: u32, last: u32) -> bool {
        first >= 1
            && first <= last
            && self.files.get(file).is_some_and(|hunks| {
                hunks.iter().any(|hunk| {
                    first >= hunk.start
                        && u64::from(last) < u64::from(hunk.start) + u64::from(hunk.len)
                })
            })
    }
}

fn new_path(raw: &str) -> Option<String> {
    let raw = raw.trim_end_matches('\t');
    if raw == "/dev/null" {
        return None;
    }
    let unquoted = if raw.starts_with('"') {
        unquote(raw)?
    } else {
        raw.to_owned()
    };
    unquoted.strip_prefix("b/").map(str::to_owned)
}

fn unquote(raw: &str) -> Option<String> {
    let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
    let mut bytes = Vec::with_capacity(inner.len());
    let mut rest = inner.bytes().peekable();
    while let Some(byte) = rest.next() {
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        let escaped = rest.next()?;
        bytes.push(match escaped {
            b'a' => 0x07,
            b'b' => 0x08,
            b'f' => 0x0c,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => 0x0b,
            b'\\' | b'"' => escaped,
            b'0'..=b'3' => {
                let mut value = u32::from(escaped - b'0');
                for _ in 0..2 {
                    let digit = rest.next().filter(|digit| (b'0'..=b'7').contains(digit))?;
                    value = value * 8 + u32::from(digit - b'0');
                }
                u8::try_from(value).ok()?
            }
            _ => return None,
        });
    }
    String::from_utf8(bytes).ok()
}

fn hunk_header(header: &str) -> Option<(u32, u32, u32)> {
    let mut parts = header.split_whitespace();
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    let (_, old_len) = range(old)?;
    let (start, new_len) = range(new)?;
    Some((old_len, start, new_len))
}

fn range(text: &str) -> Option<(u32, u32)> {
    match text.split_once(',') {
        Some((start, len)) => Some((start.parse().ok()?, len.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::DiffIndex;

    const DIFF: &str = "\
diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,4 @@ fn top()
 one
-two
+two changed
+two extra
 three
@@ -20 +21,2 @@
 twenty
+twenty-one
diff --git a/new.txt b/new.txt
new file mode 100644
--- /dev/null
+++ b/new.txt
@@ -0,0 +1,2 @@
+first
++++ not a header
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
--- a/gone.txt
+++ /dev/null
@@ -1,2 +0,0 @@
-bye
-bye
diff --git a/with space.txt b/with space.txt
--- a/with space.txt
+++ b/with space.txt\t
@@ -5 +5 @@
-old
\\ No newline at end of file
+new
diff --git \"a/\\303\\251.txt\" \"b/\\303\\251.txt\"
--- \"a/\\303\\251.txt\"
+++ \"b/\\303\\251.txt\"
@@ -1 +1 @@
-a
+b
";

    #[test]
    fn a_line_is_covered_inside_a_hunk_of_the_new_side() {
        let diff = DiffIndex::parse(DIFF);

        for line in 1..=4 {
            assert!(diff.covers("src/lib.rs", line, line), "line {line}");
        }
        assert!(diff.covers("src/lib.rs", 21, 22));
        assert!(diff.covers("src/lib.rs", 2, 4));
    }

    #[test]
    fn lines_outside_every_hunk_are_not_covered() {
        let diff = DiffIndex::parse(DIFF);

        for line in [0, 5, 20, 23, 999] {
            assert!(!diff.covers("src/lib.rs", line, line), "line {line}");
        }
    }

    #[test]
    fn a_range_must_stay_inside_one_hunk() {
        let diff = DiffIndex::parse(DIFF);

        assert!(!diff.covers("src/lib.rs", 3, 21));
        assert!(!diff.covers("src/lib.rs", 4, 5));
        assert!(!diff.covers("src/lib.rs", 4, 3));
    }

    #[test]
    fn content_that_looks_like_a_header_does_not_end_a_hunk() {
        let diff = DiffIndex::parse(DIFF);

        assert!(diff.covers("new.txt", 1, 2));
        assert!(!diff.covers("new.txt", 3, 3));
    }

    #[test]
    fn deleted_files_have_no_new_side() {
        let diff = DiffIndex::parse(DIFF);

        assert!(!diff.covers("gone.txt", 1, 1));
        assert!(!diff.covers("/dev/null", 1, 1));
    }

    #[test]
    fn paths_with_spaces_and_quoted_utf8_names_are_found() {
        let diff = DiffIndex::parse(DIFF);

        assert!(diff.covers("with space.txt", 5, 5));
        assert!(diff.covers("\u{e9}.txt", 1, 1));
    }

    #[test]
    fn unknown_files_and_garbage_cover_nothing() {
        assert!(!DiffIndex::parse(DIFF).covers("other.rs", 1, 1));
        let garbage = DiffIndex::parse("@@ nonsense @@\n+++ b/x\n@@ -1 +1 @@\n+a\n");
        assert!(garbage.covers("x", 1, 1));
        assert!(!DiffIndex::parse("").covers("x", 1, 1));
    }
}
