//! Guesses the indentation style of a buffer from its contents.
//!
//! This is a port of VS Code's `guessIndentation`
//! (`src/vs/editor/common/model/indentationGuesser.ts`), so that files are
//! detected the same way they are in VS Code.

use std::num::NonZeroU32;

use text::Rope;

const MAX_LINES_TO_SCAN: usize = 10_000;
/// Ordered by preference: even sizes win ties against odd sizes.
const ALLOWED_TAB_SIZE_GUESSES: [usize; 7] = [2, 4, 6, 8, 3, 5, 7];
const MAX_ALLOWED_TAB_SIZE_GUESS: usize = 8;

/// The indentation inferred from a buffer's contents.
///
/// A field is `None` when the contents do not give enough evidence for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DetectedIndentation {
    /// Whether the buffer is indented with tabs.
    pub hard_tabs: Option<bool>,
    /// How many spaces make up one level of indentation. Only meaningful when
    /// the buffer is indented with spaces.
    pub tab_size: Option<NonZeroU32>,
}

#[derive(Default)]
struct SpacesDiffResult {
    spaces_diff: usize,
    looks_like_alignment: bool,
}

/// Computes the difference in spaces between the indentation of two lines.
///
/// `previous_indentation` and `current_indentation` are the byte lengths of
/// the leading whitespace of `previous` and `current`.
fn spaces_diff(
    previous: &str,
    previous_indentation: usize,
    current: &str,
    current_indentation: usize,
) -> SpacesDiffResult {
    let mut result = SpacesDiffResult::default();
    let previous_bytes = previous.as_bytes();
    let current_bytes = current.as_bytes();

    // The indentation may differ in both directions, e.g. "\t" and "\t    "
    // should count as 1 tab and 4 spaces, so skip the common prefix first.
    let common_prefix_len = previous_bytes[..previous_indentation]
        .iter()
        .zip(&current_bytes[..current_indentation])
        .take_while(|(previous, current)| previous == current)
        .count();

    let count_whitespace = |indentation: &[u8]| {
        let spaces = indentation.iter().filter(|byte| **byte == b' ').count();
        (spaces, indentation.len() - spaces)
    };
    let (previous_spaces, previous_tabs) =
        count_whitespace(&previous_bytes[common_prefix_len..previous_indentation]);
    let (current_spaces, current_tabs) =
        count_whitespace(&current_bytes[common_prefix_len..current_indentation]);

    if previous_spaces > 0 && previous_tabs > 0 {
        return result;
    }
    if current_spaces > 0 && current_tabs > 0 {
        return result;
    }

    let tabs_diff = previous_tabs.abs_diff(current_tabs);
    let spaces_diff = previous_spaces.abs_diff(current_spaces);

    if tabs_diff == 0 {
        result.spaces_diff = spaces_diff;

        // Code that is aligned to a token on the previous line, e.g.
        //
        // const a = b + c,
        //       d = b - c;
        //
        // should not be taken as a hint for the indentation size.
        if spaces_diff > 0
            && current_spaces >= 1
            && current_spaces - 1 < previous_bytes.len()
            && current_spaces < current_bytes.len()
            && current_bytes[current_spaces] != b' '
            && previous_bytes[current_spaces - 1] == b' '
            && previous_bytes.last() == Some(&b',')
        {
            result.looks_like_alignment = true;
        }
        return result;
    }

    if spaces_diff % tabs_diff == 0 {
        result.spaces_diff = spaces_diff / tabs_diff;
    }
    result
}

/// Guesses the indentation of `text`.
///
/// `default_tab_size` and `default_hard_tabs` are the indentation settings
/// that apply when nothing is detected. They decide whether lines that look
/// like alignment still count as indentation.
pub fn detect_indentation(
    text: &Rope,
    default_tab_size: NonZeroU32,
    default_hard_tabs: bool,
) -> DetectedIndentation {
    // Lines with at least one tab in their indentation.
    let mut lines_indented_with_tabs = 0usize;
    // Lines indented with more than one space and no tabs.
    let mut lines_indented_with_spaces = 0usize;

    // The latest line that contained non-whitespace characters.
    let mut previous_line = String::new();
    let mut previous_line_indentation = 0;

    let mut spaces_diff_counts = [0usize; MAX_ALLOWED_TAB_SIZE_GUESS + 1];

    let mut lines = text.chunks().lines();
    for _ in 0..MAX_LINES_TO_SCAN {
        let Some(line) = lines.next() else {
            break;
        };

        let mut line_tabs = 0;
        let mut line_spaces = 0;
        let mut line_indentation = None;
        for (index, byte) in line.bytes().enumerate() {
            match byte {
                b'\t' => line_tabs += 1,
                b' ' => line_spaces += 1,
                _ => {
                    line_indentation = Some(index);
                    break;
                }
            }
        }

        let Some(line_indentation) = line_indentation else {
            continue;
        };

        if line_tabs > 0 {
            lines_indented_with_tabs += 1;
        } else if line_spaces > 1 {
            lines_indented_with_spaces += 1;
        }

        let diff = spaces_diff(
            &previous_line,
            previous_line_indentation,
            line,
            line_indentation,
        );

        // Alignment is skipped entirely, unless it matches the configured
        // indentation, as in nested markdown lists:
        //
        // - item1
        //   - item2
        if diff.looks_like_alignment
            && !(!default_hard_tabs && default_tab_size.get() as usize == diff.spaces_diff)
        {
            continue;
        }

        if let Some(count) = spaces_diff_counts.get_mut(diff.spaces_diff) {
            *count += 1;
        }

        previous_line.clear();
        previous_line.push_str(line);
        previous_line_indentation = line_indentation;
    }

    let hard_tabs = if lines_indented_with_tabs == lines_indented_with_spaces {
        None
    } else {
        Some(lines_indented_with_tabs > lines_indented_with_spaces)
    };

    let mut tab_size = None;
    if !hard_tabs.unwrap_or(default_hard_tabs) {
        let mut best_score = 0;
        for candidate in ALLOWED_TAB_SIZE_GUESSES {
            let score = spaces_diff_counts[candidate];
            if score > best_score {
                best_score = score;
                tab_size = Some(candidate);
            }
        }

        // Let 2 win over 4 when it has at least 2/3 of the occurrences of 4.
        // In e.g. YAML deeper nesting produces some 4-space diffs even though
        // the file is indented with 2 spaces.
        let twos = spaces_diff_counts[2];
        let fours = spaces_diff_counts[4];
        if tab_size == Some(4) && fours > 0 && twos > 0 && twos * 3 >= fours * 2 {
            tab_size = Some(2);
        }
    }

    DetectedIndentation {
        hard_tabs,
        tab_size: tab_size.and_then(|size| NonZeroU32::new(size as u32)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mirrors VS Code's `testGuessIndentation`: the indentation that ends up
    /// in effect once the detected values are applied over the defaults.
    fn effective_indentation(
        default_hard_tabs: bool,
        default_tab_size: u32,
        lines: &[&str],
    ) -> (bool, u32) {
        let default_tab_size = NonZeroU32::new(default_tab_size).expect("tab size is non-zero");
        let text = Rope::from(lines.join("\n").as_str());
        let detected = detect_indentation(&text, default_tab_size, default_hard_tabs);
        let hard_tabs = detected.hard_tabs.unwrap_or(default_hard_tabs);
        let tab_size = detected
            .tab_size
            .filter(|_| !hard_tabs)
            .unwrap_or(default_tab_size);
        (hard_tabs, tab_size.get())
    }

    #[track_caller]
    fn test_guess(
        default_insert_spaces: bool,
        default_tab_size: u32,
        expected_insert_spaces: bool,
        expected_tab_size: u32,
        lines: &[&str],
    ) {
        assert_eq!(
            effective_indentation(!default_insert_spaces, default_tab_size, lines),
            (!expected_insert_spaces, expected_tab_size),
            "lines: {lines:#?}"
        );
    }

    enum TabSize {
        /// The tab size cannot be guessed.
        Unknown,
        /// The tab size is always guessed.
        Always(u32),
        /// The tab size is only guessed when indenting with spaces.
        WithSpaces(u32),
    }

    /// Mirrors VS Code's `assertGuess`: `insert_spaces` is `None` when it
    /// cannot be guessed.
    #[track_caller]
    fn assert_guess(insert_spaces: Option<bool>, tab_size: TabSize, lines: &[&str]) {
        const DEFAULT_A: u32 = 13370;
        const DEFAULT_B: u32 = 13371;
        match (insert_spaces, tab_size) {
            (None, TabSize::Unknown) => {
                test_guess(true, DEFAULT_A, true, DEFAULT_A, lines);
                test_guess(false, DEFAULT_B, false, DEFAULT_B, lines);
            }
            (None, TabSize::Always(size)) => {
                test_guess(true, DEFAULT_A, true, size, lines);
                test_guess(false, DEFAULT_B, false, size, lines);
            }
            (None, TabSize::WithSpaces(size)) => {
                test_guess(true, DEFAULT_A, true, size, lines);
                test_guess(false, DEFAULT_B, false, DEFAULT_B, lines);
            }
            (Some(insert_spaces), TabSize::Unknown) => {
                test_guess(true, DEFAULT_A, insert_spaces, DEFAULT_A, lines);
                test_guess(false, DEFAULT_B, insert_spaces, DEFAULT_B, lines);
            }
            (Some(insert_spaces), TabSize::Always(size)) => {
                test_guess(true, DEFAULT_A, insert_spaces, size, lines);
                test_guess(false, DEFAULT_B, insert_spaces, size, lines);
            }
            (Some(true), TabSize::WithSpaces(size)) => {
                test_guess(true, DEFAULT_A, true, size, lines);
                test_guess(false, DEFAULT_B, true, size, lines);
            }
            (Some(false), TabSize::WithSpaces(_)) => {
                test_guess(true, DEFAULT_A, false, DEFAULT_A, lines);
                test_guess(false, DEFAULT_B, false, DEFAULT_B, lines);
            }
        }
    }

    use TabSize::*;

    #[test]
    fn test_guess_indentation() {
        // No clues.
        assert_guess(None, Unknown, &["x", "x", "x", "x", "x", "x", "x"]);
        // No spaces, 1xTAB.
        assert_guess(Some(false), Unknown, &["\tx", "x", "x", "x", "x", "x", "x"]);
        // 1x2.
        assert_guess(
            Some(true),
            Always(2),
            &["  x", "x", "x", "x", "x", "x", "x"],
        );
        // 7xTAB.
        assert_guess(
            Some(false),
            Unknown,
            &["\tx", "\tx", "\tx", "\tx", "\tx", "\tx", "\tx"],
        );
        // 4x2, 4xTAB.
        assert_guess(
            None,
            WithSpaces(2),
            &["\tx", "  x", "\tx", "  x", "\tx", "  x", "\tx", "  x"],
        );
        // 4x1, 4xTAB.
        assert_guess(
            Some(false),
            Unknown,
            &["\tx", " x", "\tx", " x", "\tx", " x", "\tx", " x"],
        );
        // 4x2, 5xTAB.
        assert_guess(
            Some(false),
            Unknown,
            &[
                "\tx", "\tx", "  x", "\tx", "  x", "\tx", "  x", "\tx", "  x",
            ],
        );
        // 1x2, 5xTAB.
        assert_guess(
            Some(false),
            Unknown,
            &["\tx", "\tx", "x", "\tx", "x", "\tx", "x", "\tx", "  x"],
        );
        // 1x4, 5xTAB.
        assert_guess(
            Some(false),
            Unknown,
            &["\tx", "\tx", "x", "\tx", "x", "\tx", "x", "\tx", "    x"],
        );
        // 1x2, 1x4, 5xTAB.
        assert_guess(
            Some(false),
            Unknown,
            &["\tx", "\tx", "x", "\tx", "x", "\tx", "  x", "\tx", "    x"],
        );
        // 7x1: 1 space is never guessed as an indentation.
        assert_guess(
            None,
            Unknown,
            &["x", " x", " x", " x", " x", " x", " x", " x"],
        );
        // 1x10, 6x1.
        assert_guess(
            Some(true),
            Unknown,
            &["x", "          x", " x", " x", " x", " x", " x", " x"],
        );
        // Whitespace lines don't count.
        assert_guess(
            None,
            Unknown,
            &[
                "",
                "  ",
                "    ",
                "      ",
                "        ",
                "          ",
                "            ",
                "              ",
            ],
        );
        // 6x3, 3x4.
        assert_guess(
            Some(true),
            Always(3),
            &[
                "x", "   x", "   x", "    x", "x", "   x", "   x", "    x", "x", "   x", "   x",
                "    x",
            ],
        );
        // 6x5, 3x4.
        assert_guess(
            Some(true),
            Always(5),
            &[
                "x", "     x", "     x", "    x", "x", "     x", "     x", "    x", "x", "     x",
                "     x", "    x",
            ],
        );
        // 6x7, 1x5, 2x4.
        assert_guess(
            Some(true),
            Always(7),
            &[
                "x", "       x", "       x", "     x", "x", "       x", "       x", "    x", "x",
                "       x", "       x", "    x",
            ],
        );
        // 8x2.
        assert_guess(
            Some(true),
            Always(2),
            &[
                "x", "  x", "  x", "  x", "  x", "x", "  x", "  x", "  x", "  x",
            ],
        );
        // 8x2.
        assert_guess(
            Some(true),
            Always(2),
            &[
                "x", "  x", "  x", "x", "  x", "  x", "x", "  x", "  x", "x", "  x", "  x",
            ],
        );
        // 4x2, 4x4.
        assert_guess(
            Some(true),
            Always(2),
            &[
                "x", "  x", "    x", "x", "  x", "    x", "x", "  x", "    x", "x", "  x", "    x",
            ],
        );
        // 6x2, 3x4.
        assert_guess(
            Some(true),
            Always(2),
            &[
                "x", "  x", "  x", "    x", "x", "  x", "  x", "    x", "x", "  x", "  x", "    x",
            ],
        );
        // 4x2, 4x4.
        assert_guess(
            Some(true),
            Always(2),
            &[
                "x", "  x", "  x", "    x", "    x", "x", "  x", "  x", "    x", "    x",
            ],
        );
        // 2x2, 4x4.
        assert_guess(
            Some(true),
            Always(2),
            &["x", "  x", "    x", "    x", "x", "  x", "    x", "    x"],
        );
        // 8x4.
        assert_guess(
            Some(true),
            Always(4),
            &[
                "x", "    x", "    x", "x", "    x", "    x", "x", "    x", "    x", "x", "    x",
                "    x",
            ],
        );
        // 2x2, 4x4, 2x6.
        assert_guess(
            Some(true),
            Always(2),
            &[
                "x", "  x", "    x", "    x", "      x", "x", "  x", "    x", "    x", "      x",
            ],
        );
        // 1x2, 2x4, 2x6, 1x8.
        assert_guess(
            Some(true),
            Always(2),
            &[
                "x",
                "  x",
                "    x",
                "    x",
                "      x",
                "      x",
                "        x",
            ],
        );
        // 6x4, 2x5, 2x8.
        assert_guess(
            Some(true),
            Always(4),
            &[
                "x",
                "    x",
                "    x",
                "    x",
                "     x",
                "        x",
                "x",
                "    x",
                "    x",
                "    x",
                "     x",
                "        x",
            ],
        );
        // 3x4, 1x5, 2x8.
        assert_guess(
            Some(true),
            Always(4),
            &[
                "x",
                "    x",
                "    x",
                "    x",
                "     x",
                "        x",
                "        x",
            ],
        );
        // 6x4, 2x5, 4x8.
        assert_guess(
            Some(true),
            Always(4),
            &[
                "x",
                "x",
                "    x",
                "    x",
                "     x",
                "        x",
                "        x",
                "x",
                "x",
                "    x",
                "    x",
                "     x",
                "        x",
                "        x",
            ],
        );
        // 5x1, 2x0, 1x3, 2x4.
        assert_guess(
            Some(true),
            Always(3),
            &[
                "x", " x", " x", " x", " x", " x", "x", "   x", "    x", "    x",
            ],
        );
        // Mixed whitespace 1.
        assert_guess(Some(false), Unknown, &["\t x", " \t x", "\tx"]);
        // Mixed whitespace 2.
        assert_guess(Some(false), Unknown, &["\tx", "\t    x"]);
    }

    #[test]
    fn test_comment_lines_do_not_affect_tab_size() {
        // https://github.com/microsoft/vscode/issues/44991
        assert_guess(
            Some(true),
            Always(4),
            &[
                "a = 10             # 0 space indent",
                "b = 5              # 0 space indent",
                "if a > 10:         # 0 space indent",
                "    a += 1         # 4 space indent      delta 4 spaces",
                "    if b > 5:      # 4 space indent",
                "        b += 1     # 8 space indent      delta 4 spaces",
                "        b += 1     # 8 space indent",
                "        b += 1     # 8 space indent",
                "# comment line 1   # 0 space indent      delta 8 spaces",
                "# comment line 2   # 0 space indent",
                "# comment line 3   # 0 space indent",
                "        b += 1     # 8 space indent      delta 8 spaces",
                "        b += 1     # 8 space indent",
                "        b += 1     # 8 space indent",
            ],
        );
    }

    #[test]
    fn test_alignment_is_ignored() {
        // https://github.com/microsoft/vscode/issues/55818
        assert_guess(
            Some(true),
            Always(2),
            &[
                "",
                "/* REQUIRE */",
                "",
                "const foo = require ( 'foo' ),",
                "      bar = require ( 'bar' );",
                "",
                "/* MY FN */",
                "",
                "function myFn () {",
                "",
                "  const asd = 1,",
                "        dsa = 2;",
                "",
                "  return bar ( foo ( asd ) );",
                "",
                "}",
                "",
                "/* EXPORT */",
                "",
                "module.exports = myFn;",
                "",
            ],
        );
    }

    #[test]
    fn test_tabs_win_over_occasional_spaces() {
        // https://github.com/microsoft/vscode/issues/70832
        assert_guess(
            Some(false),
            Unknown,
            &[
                "x", "x", "x", "x", "\tx", "\t\tx", "    x", "\t\tx", "\tx", "\t\tx", "\tx", "\tx",
                "\tx", "\tx", "x",
            ],
        );
    }

    #[test]
    fn test_inline_whitespace_and_markdown_lists() {
        // https://github.com/microsoft/vscode/issues/62143
        assert_guess(Some(true), Always(2), &["x", "x", "  x", "  x"]);
        assert_guess(Some(true), Always(2), &["x", "  - item2", "  - item3"]);
        test_guess(true, 2, true, 2, &["x x", "  x", "  x"]);
        test_guess(true, 2, true, 2, &["x x", "  x", "  x", "    x"]);
        test_guess(
            true,
            2,
            true,
            2,
            &["<!--test1.md -->", "- item1", "  - item2", "    - item3"],
        );
    }

    #[test]
    fn test_single_indented_line() {
        // https://github.com/microsoft/vscode/issues/84217
        assert_guess(
            Some(true),
            Always(4),
            &["def main():", "    print('hello')"],
        );
        assert_guess(
            Some(true),
            Always(4),
            &[
                "def main():",
                "    with open('foo') as fp:",
                "        print(fp.read())",
            ],
        );
    }

    #[test]
    fn test_yaml_indented_with_two_spaces() {
        // https://github.com/microsoft/vscode/issues/65668
        assert_guess(
            Some(true),
            Always(2),
            &[
                "version: 2",
                "",
                "jobs:",
                "  build:",
                "    docker:",
                "      - circleci/golang:1.11",
                "",
                "  environment:",
                "    TEST_RESULTS: /tmp/test-results",
                "",
                "  steps:",
                "    - checkout",
                "    - run: mkdir -p $TEST_RESULTS",
                "",
                "    - restore_cache:",
                "        keys:",
                "          - v1-pkg-cache",
                "",
                "    - run:",
                "        name: dep ensure",
                "        command: dep ensure -v",
                "",
                "    - run:",
                "        name: Run unit tests",
                "        command: |",
                "          trap \"go-junit-report <${TEST_RESULTS}/go-test.out > ${TEST_RESULTS}/go-test-report.xml\" EXIT",
                "          go test -v ./... | tee ${TEST_RESULTS}/go-test.out",
                "",
                "    - run:",
                "        name: Build",
                "        command: go build -v",
                "",
                "    - save_cache:",
                "        key: v1-pkg-cache",
                "        paths:",
                "          - \"/go/pkg\"",
                "",
                "    - store_artifacts:",
                "        path: /tmp/test-results",
                "        destination: raw-test-output",
                "",
                "    - store_test_results:",
                "        path: /tmp/test-results",
            ],
        );
    }

    #[test]
    fn test_predominant_four_spaces_win_over_two() {
        // https://github.com/microsoft/vscode/issues/249040
        assert_guess(
            Some(true),
            Always(4),
            &[
                "function foo() {",
                "    let a = 1;",
                "    let b = 2;",
                "    if (true) {",
                "        console.log(a);",
                "        console.log(b);",
                "    }",
                "    const obj = {",
                "      x: 1,",
                "      y: 2",
                "    };",
                "    return obj;",
                "}",
            ],
        );
    }

    #[test]
    fn test_non_ascii_lines() {
        let text = Rope::from("fn main() {\n    let ä = 1,\n    if ä {\n        ä;\n    }\n}");
        let detected = detect_indentation(&text, NonZeroU32::new(8).unwrap(), true);
        assert_eq!(
            detected,
            DetectedIndentation {
                hard_tabs: Some(false),
                tab_size: NonZeroU32::new(4),
            }
        );
    }
}
