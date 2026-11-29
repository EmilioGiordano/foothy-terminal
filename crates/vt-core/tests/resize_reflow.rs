use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use vt_core::{Scroll, TermSize, Terminal};

fn terminal(cols: usize, rows: usize) -> Terminal {
    Terminal::new(TermSize::new(cols, rows))
}

fn size(cols: usize, rows: usize) -> TermSize {
    TermSize::new(cols, rows)
}

fn row_text(t: &Terminal, line: i32) -> (String, bool) {
    let grid = t.term().grid();
    let mut text = String::new();
    let mut wrapped = false;
    for col in 0..grid.columns() {
        let cell = &grid[Point::new(Line(line), Column(col))];
        if col == grid.columns() - 1 {
            wrapped = cell.flags.contains(Flags::WRAPLINE);
        }
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }
        text.push(cell.c);
    }
    (text, wrapped)
}

fn buffer_lines(t: &Terminal) -> std::ops::Range<i32> {
    let grid = t.term().grid();
    -(grid.history_size() as i32)..grid.screen_lines() as i32
}

fn without_trailing_blanks(mut rows: Vec<String>) -> Vec<String> {
    while rows.last().is_some_and(|l| l.is_empty()) {
        rows.pop();
    }
    rows
}

/// Every row of the buffer, scrollback included, as it is laid out.
fn buffer_rows(t: &Terminal) -> Vec<String> {
    without_trailing_blanks(
        buffer_lines(t)
            .map(|line| row_text(t, line).0.trim_end().to_string())
            .collect(),
    )
}

/// Every line of the buffer, scrollback included, with wrapped rows joined.
fn logical_lines(t: &Terminal) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for line in buffer_lines(t) {
        let (text, wrapped) = row_text(t, line);
        current.push_str(&text);
        if wrapped {
            continue;
        }
        out.push(current.trim_end().to_string());
        current.clear();
    }
    without_trailing_blanks(out)
}

fn screen_rows(t: &Terminal) -> Vec<String> {
    (0..t.size().screen_lines).map(|l| t.line_text(l)).collect()
}

/// A wide char with no spacer after it, or a spacer with no wide char before it.
fn assert_wide_cells_are_paired(t: &Terminal) {
    let grid = t.term().grid();
    for line in buffer_lines(t) {
        for col in 0..grid.columns() {
            let flags = grid[Point::new(Line(line), Column(col))].flags;
            if flags.contains(Flags::WIDE_CHAR) {
                assert!(
                    col + 1 < grid.columns()
                        && grid[Point::new(Line(line), Column(col + 1))]
                            .flags
                            .contains(Flags::WIDE_CHAR_SPACER),
                    "wide char at line {line} col {col} has no spacer"
                );
            }
            if flags.contains(Flags::WIDE_CHAR_SPACER) {
                assert!(
                    col > 0
                        && grid[Point::new(Line(line), Column(col - 1))]
                            .flags
                            .contains(Flags::WIDE_CHAR),
                    "spacer at line {line} col {col} has no wide char before it"
                );
            }
        }
    }
}

const LONG: &str = "0123456789abcdefghijklmno";

#[test]
fn shrinking_splits_a_long_line_and_keeps_its_text() {
    let mut t = terminal(10, 5);
    t.feed(LONG.as_bytes());
    t.resize(size(7, 5));
    assert_eq!(buffer_rows(&t), ["0123456", "789abcd", "efghijk", "lmno"]);
    assert_eq!(logical_lines(&t), [LONG]);
}

#[test]
fn shrinking_then_growing_back_restores_the_original_rows() {
    let mut t = terminal(10, 5);
    t.feed(LONG.as_bytes());
    t.resize(size(7, 5));
    t.resize(size(10, 5));
    assert_eq!(
        screen_rows(&t),
        ["0123456789", "abcdefghij", "klmno", "", ""]
    );
    assert_eq!(logical_lines(&t), [LONG]);
}

#[test]
fn growing_rejoins_a_line_that_was_split_by_the_old_width() {
    let mut t = terminal(10, 5);
    t.feed(LONG.as_bytes());
    t.resize(size(30, 5));
    assert_eq!(screen_rows(&t)[0], LONG);
    assert_eq!(screen_rows(&t)[1], "");
}

#[test]
fn growing_does_not_join_lines_ended_by_a_newline() {
    let mut t = terminal(10, 5);
    t.feed(b"abcdefghij\r\nsecond");
    t.resize(size(30, 5));
    assert_eq!(screen_rows(&t)[0], "abcdefghij");
    assert_eq!(screen_rows(&t)[1], "second");
}

#[test]
fn the_cursor_follows_its_text_through_a_reflow() {
    let mut t = terminal(10, 5);
    t.feed(LONG.as_bytes());

    t.resize(size(7, 5));
    let (row, col) = t.cursor();
    assert_eq!(t.line_text(row), "lmno");
    assert_eq!(col, 4);

    t.resize(size(30, 5));
    let (row, col) = t.cursor();
    assert_eq!(t.line_text(row), LONG);
    assert_eq!(col, 25);
}

#[test]
fn a_line_exactly_the_width_survives_shrinking_and_growing() {
    let mut t = terminal(10, 5);
    t.feed(b"0123456789\r\nnext");
    t.resize(size(5, 5));
    assert_eq!(logical_lines(&t), ["0123456789", "next"]);
    t.resize(size(10, 5));
    assert_eq!(screen_rows(&t)[..2], ["0123456789", "next"]);
    t.resize(size(30, 5));
    assert_eq!(screen_rows(&t)[..2], ["0123456789", "next"]);
}

#[test]
fn a_line_exactly_the_width_does_not_wrap_into_the_next_row_when_grown() {
    let mut t = terminal(10, 5);
    t.feed(b"0123456789");
    t.resize(size(20, 5));
    t.feed(b"X");
    assert_eq!(screen_rows(&t)[0], "0123456789X");
    assert_eq!(screen_rows(&t)[1], "");
}

#[test]
fn a_wide_char_in_the_last_column_pair_moves_whole_when_the_width_shrinks() {
    let mut t = terminal(6, 5);
    t.feed("abcd中".as_bytes());
    assert_eq!(t.line_text(0), "abcd中");

    t.resize(size(5, 5));
    assert_wide_cells_are_paired(&t);
    assert_eq!(buffer_rows(&t), ["abcd", "中"]);
    assert_eq!(logical_lines(&t), ["abcd中"]);
}

#[test]
fn a_wide_char_that_was_pushed_down_comes_back_when_the_width_grows() {
    let mut t = terminal(6, 5);
    t.feed("abcd中".as_bytes());
    t.resize(size(5, 5));
    t.resize(size(6, 5));
    assert_wide_cells_are_paired(&t);
    assert_eq!(buffer_rows(&t), ["abcd中"]);
}

#[test]
fn a_wide_char_that_wrapped_on_its_own_stays_one_line_after_growing() {
    let mut t = terminal(5, 5);
    t.feed("abcd中e".as_bytes());
    assert_eq!(t.line_text(0), "abcd");
    t.resize(size(8, 5));
    assert_wide_cells_are_paired(&t);
    assert_eq!(t.line_text(0), "abcd中e");
    assert_eq!(t.line_text(1), "");
}

#[test]
fn wide_chars_stay_paired_through_every_width() {
    let mut t = terminal(12, 6);
    t.feed("中文字符ab中文cd".as_bytes());
    for cols in [11, 7, 5, 3, 2, 4, 9, 12, 20] {
        t.resize(size(cols, 6));
        assert_wide_cells_are_paired(&t);
        assert_eq!(logical_lines(&t), ["中文字符ab中文cd"], "at {cols} columns");
    }
}

fn numbered(t: &mut Terminal, count: usize) {
    for i in 1..=count {
        t.feed(format!("line {i}\r\n").as_bytes());
    }
}

fn expected_numbered(count: usize) -> Vec<String> {
    (1..=count).map(|i| format!("line {i}")).collect()
}

#[test]
fn scrollback_survives_a_width_change() {
    let mut t = terminal(10, 3);
    numbered(&mut t, 20);
    t.resize(size(5, 3));
    assert_eq!(logical_lines(&t), expected_numbered(20));
    t.resize(size(10, 3));
    assert_eq!(logical_lines(&t), expected_numbered(20));
}

#[test]
fn scrollback_survives_a_height_change() {
    let mut t = terminal(10, 3);
    numbered(&mut t, 20);
    t.resize(size(10, 8));
    assert_eq!(logical_lines(&t), expected_numbered(20));
    t.resize(size(10, 2));
    assert_eq!(logical_lines(&t), expected_numbered(20));
}

#[test]
fn display_offset_never_exceeds_the_history_after_a_resize() {
    for (cols, rows) in [(5, 3), (30, 3), (10, 8), (10, 2), (4, 6), (2, 1)] {
        let mut t = terminal(10, 3);
        numbered(&mut t, 20);
        t.scroll(Scroll::Delta(9999));
        assert!(t.display_offset() > 0, "the viewport never scrolled");
        t.resize(size(cols, rows));
        let history = t.term().grid().history_size();
        assert!(
            t.display_offset() > 0 && t.display_offset() <= history,
            "offset {} outside 1..={history} at {cols}x{rows}",
            t.display_offset()
        );
        for row in 0..rows {
            let _ = t.line_text(row);
        }
    }
}

#[test]
fn a_scrolled_viewport_still_shows_a_contiguous_slice_after_a_resize() {
    let mut t = terminal(10, 3);
    numbered(&mut t, 20);
    t.scroll(Scroll::Delta(5));
    t.resize(size(10, 4));
    let rows = screen_rows(&t);
    let first: usize = rows[0].strip_prefix("line ").unwrap().parse().unwrap();
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(*row, format!("line {}", first + i));
    }
}

#[test]
fn growing_taller_pulls_history_back_onto_the_screen() {
    let mut t = terminal(10, 3);
    numbered(&mut t, 10);
    assert_eq!(screen_rows(&t), ["line 9", "line 10", ""]);
    t.resize(size(10, 6));
    assert_eq!(
        screen_rows(&t),
        ["line 6", "line 7", "line 8", "line 9", "line 10", ""]
    );
    assert_eq!(t.cursor(), (5, 0));
}

#[test]
fn the_alternate_screen_does_not_reflow() {
    let mut t = terminal(10, 4);
    t.feed(b"\x1b[?1049h");
    t.feed(b"0123456789\r\nab");
    t.resize(size(5, 4));
    assert_eq!(t.line_text(0), "01234");
    assert_eq!(t.line_text(1), "ab");
    assert_eq!(t.line_text(2), "");
}

#[test]
fn the_primary_screen_is_intact_after_resizing_inside_the_alternate_screen() {
    let mut t = terminal(10, 4);
    t.feed(LONG.as_bytes());
    t.feed(b"\x1b[?1049h");
    t.feed(b"alternate");
    t.resize(size(5, 4));
    t.feed(b"\x1b[?1049l");
    assert_eq!(
        buffer_rows(&t),
        ["01234", "56789", "abcde", "fghij", "klmno"]
    );
    assert_eq!(logical_lines(&t), [LONG]);
    t.resize(size(10, 4));
    assert_eq!(screen_rows(&t)[..3], ["0123456789", "abcdefghij", "klmno"]);
}

// Two columns is alacritty_terminal's MIN_COLUMNS. At one column a wide char
// reflows forever and allocates until the process dies: never test below two.
#[test]
fn the_narrowest_width_holds_a_line_and_grows_back() {
    let mut t = terminal(10, 12);
    t.feed(b"abcdef");
    t.resize(size(2, 12));
    assert_eq!(buffer_rows(&t), ["ab", "cd", "ef"]);
    t.resize(size(10, 12));
    assert_eq!(buffer_rows(&t), ["abcdef"]);
}

#[test]
fn one_row_keeps_the_cursor_line_and_scrolls_the_rest_into_history() {
    let mut t = terminal(10, 4);
    t.feed(b"one\r\ntwo\r\nthree");
    t.resize(size(10, 1));
    assert_eq!(t.line_text(0), "three");
    assert_eq!(t.cursor(), (0, 5));
    assert_eq!(logical_lines(&t), ["one", "two", "three"]);
}

#[test]
fn the_smallest_size_does_not_panic_and_recovers() {
    let mut t = terminal(10, 4);
    t.feed(b"one\r\ntwo\r\nthree ");
    t.feed("中x".as_bytes());
    t.resize(size(2, 1));
    assert_wide_cells_are_paired(&t);
    t.feed(b"zz");
    t.resize(size(10, 4));
    assert_wide_cells_are_paired(&t);
    assert_eq!(logical_lines(&t), ["one", "two", "three 中xzz"]);
}
