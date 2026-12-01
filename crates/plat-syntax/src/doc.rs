//! # A layout engine for the formatter
//!
//! Deciding where to break lines is the hard part of formatting. The idea used
//! here comes from Wadler's "A prettier printer" and the Prettier formatter:
//! separate *what could break* from *what does*.
//!
//! The formatter builds a `Doc`, which describes text with possible line
//! breaks, gathered into groups:
//!
//! ```text
//! group( "f(" indent( softline "a," line "b" ) softline ")" )
//! ```
//!
//! `render` then decides for each group, from the outside in: if its text fits
//! in the rest of the line, print it *flat*, with every `line` as a space and
//! every `softline` as nothing. Otherwise print it *broken*, with a newline at
//! each of them.
//!
//! ```text
//! f(a, b)             flat
//!
//! f(                  broken
//!   a,
//!   b
//! )
//! ```
//!
//! Groups inside a broken group get their own chance to be flat, which is why
//! the outermost construct breaks first.
//!
//! A group can also be *forced* to break. That is how the formatter keeps a
//! construct split if its author split it (DECISIONS D-34).

/// The widest line the formatter produces, if it can.
pub(crate) const WIDTH: usize = 100;

const INDENT: usize = 2;

#[derive(Debug, Clone)]
pub(crate) enum Doc {
    Nil,
    /// Text without newlines.
    Text(String),
    /// Source copied as it is, such as a string literal. It may contain
    /// newlines, and the lines after the first are not indented.
    Verbatim(String),
    /// A space when flat, a newline when broken.
    Line,
    /// Nothing when flat, a newline when broken.
    SoftLine,
    /// Always a newline.
    HardLine,
    Concat(Vec<Doc>),
    /// Indents what is inside, if the enclosing group is broken. In a flat
    /// group there is nothing to indent, except a block that spans lines, as in
    /// `f(x, { ... })`, and that has its own indentation.
    Indent(Box<Doc>),
    Group {
        force: bool,
        doc: Box<Doc>,
    },
    /// One thing when broken, another when flat.
    IfBreak(Box<Doc>, Box<Doc>),
    /// A comment at the end of the line. It does not count towards the width,
    /// since moving code because of a comment would be surprising.
    Suffix(String),
}

impl Doc {
    pub(crate) fn text(s: impl Into<String>) -> Doc {
        Doc::Text(s.into())
    }

    pub(crate) fn indent(doc: Doc) -> Doc {
        Doc::Indent(Box::new(doc))
    }

    pub(crate) fn group(force: bool, doc: Doc) -> Doc {
        let doc = Box::new(doc);
        Doc::Group { force, doc }
    }

    pub(crate) fn if_break(broken: Doc, flat: Doc) -> Doc {
        Doc::IfBreak(Box::new(broken), Box::new(flat))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Flat,
    Broken,
}

/// What is left to print: a document, its indentation, and its mode.
type Work<'a> = (usize, Mode, &'a Doc);

/// Lays out a document. Uses its own stack instead of recursion, so deep
/// documents are fine.
pub(crate) fn render(doc: &Doc) -> String {
    let mut out = String::new();
    let mut column = 0;
    let mut stack: Vec<Work<'_>> = vec![(0, Mode::Broken, doc)];
    while let Some((indent, mode, doc)) = stack.pop() {
        match doc {
            Doc::Nil => {}
            Doc::Text(s) => {
                out.push_str(s);
                column += width(s);
            }
            Doc::Verbatim(s) => {
                out.push_str(s);
                column = match s.rsplit_once('\n') {
                    Some((_, last)) => width(last),
                    None => column + width(s),
                };
            }
            Doc::Line if mode == Mode::Flat => {
                out.push(' ');
                column += 1;
            }
            Doc::SoftLine if mode == Mode::Flat => {}
            Doc::Line | Doc::SoftLine | Doc::HardLine => {
                newline(&mut out, indent);
                column = indent;
            }
            Doc::Concat(docs) => {
                stack.extend(docs.iter().rev().map(|d| (indent, mode, d)));
            }
            Doc::Indent(doc) => {
                let more = if mode == Mode::Broken { INDENT } else { 0 };
                stack.push((indent + more, mode, doc));
            }
            Doc::Group { force, doc } => {
                let room = WIDTH.saturating_sub(column);
                let flat = !force && fits(doc, &stack, room);
                let mode = if flat { Mode::Flat } else { Mode::Broken };
                stack.push((indent, mode, doc));
            }
            Doc::IfBreak(broken, flat) => {
                let chosen = if mode == Mode::Flat { flat } else { broken };
                stack.push((indent, mode, chosen));
            }
            Doc::Suffix(s) => out.push_str(s),
        }
    }
    let end = out.trim_end().len();
    out.truncate(end);
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Starts a new line, without leaving spaces at the end of the old one.
fn newline(out: &mut String, indent: usize) {
    let end = out.trim_end_matches(' ').len();
    out.truncate(end);
    out.push('\n');
    out.extend(std::iter::repeat_n(' ', indent));
}

/// Does `doc`, printed flat, fit in `room` together with whatever follows it on
/// the same line? Only the first line counts: in `f(x) { |y| ...`, a block that
/// spans lines does not force the arguments apart.
fn fits(doc: &Doc, rest: &[Work<'_>], room: usize) -> bool {
    let mut room = room;
    let mut rest = rest.iter().rev();
    let mut stack: Vec<(Mode, &Doc)> = vec![(Mode::Flat, doc)];
    loop {
        let (mode, doc) = match stack.pop() {
            Some(work) => work,
            None => match rest.next() {
                Some(&(_, mode, doc)) => (mode, doc),
                None => return true,
            },
        };
        let used = match doc {
            Doc::Nil | Doc::Suffix(_) => 0,
            Doc::Text(s) => width(s),
            Doc::Verbatim(s) => match s.split_once('\n') {
                Some((first, _)) => return width(first) <= room,
                None => width(s),
            },
            Doc::HardLine => return true,
            Doc::Line | Doc::SoftLine if mode == Mode::Broken => return true,
            Doc::Line => 1,
            Doc::SoftLine => 0,
            Doc::Concat(docs) => {
                stack.extend(docs.iter().rev().map(|d| (mode, d)));
                0
            }
            Doc::Indent(doc) => {
                stack.push((mode, doc));
                0
            }
            Doc::Group { force, doc } => {
                let mode = if *force { Mode::Broken } else { mode };
                stack.push((mode, doc));
                0
            }
            Doc::IfBreak(broken, flat) => {
                let chosen = if mode == Mode::Flat { flat } else { broken };
                stack.push((mode, chosen));
                0
            }
        };
        if used > room {
            return false;
        }
        room -= used;
    }
}

fn width(s: &str) -> usize {
    s.chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(args: &[&str], force: bool) -> Doc {
        let mut inner = vec![Doc::SoftLine];
        for (i, arg) in args.iter().enumerate() {
            if i > 0 {
                inner.extend([Doc::text(","), Doc::Line]);
            }
            inner.push(Doc::text(*arg));
        }
        inner.push(Doc::if_break(Doc::text(","), Doc::Nil));
        let parts = vec![
            Doc::text("f("),
            Doc::indent(Doc::Concat(inner)),
            Doc::SoftLine,
            Doc::text(")"),
        ];
        Doc::group(force, Doc::Concat(parts))
    }

    #[test]
    fn short_groups_are_flat() {
        assert_eq!(render(&call(&["a", "b"], false)), "f(a, b)\n");
    }

    #[test]
    fn forced_groups_break() {
        assert_eq!(render(&call(&["a", "b"], true)), "f(\n  a,\n  b,\n)\n");
    }

    #[test]
    fn the_limit_is_exact() {
        // `f(` + arg + `)` is three more than the argument.
        let fits = "x".repeat(WIDTH - 3);
        let too_wide = "x".repeat(WIDTH - 2);
        assert_eq!(render(&call(&[&fits], false)).lines().count(), 1);
        assert_eq!(render(&call(&[&too_wide], false)).lines().count(), 3);
    }

    #[test]
    fn what_follows_a_group_counts() {
        let arg = "x".repeat(WIDTH - 3);
        let doc = Doc::Concat(vec![call(&[&arg], false), Doc::text(";")]);
        assert_eq!(render(&doc).lines().count(), 3);
    }

    #[test]
    fn comments_at_the_end_do_not_count() {
        let arg = "x".repeat(WIDTH - 3);
        let comment = Doc::Suffix(" // note".into());
        let doc = Doc::Concat(vec![call(&[&arg], false), comment]);
        assert_eq!(render(&doc).lines().count(), 1);
    }

    #[test]
    fn no_spaces_at_the_end_of_lines() {
        let doc = Doc::indent(Doc::Concat(vec![
            Doc::text("a "),
            Doc::HardLine,
            Doc::HardLine,
            Doc::text("b"),
        ]));
        assert_eq!(render(&doc), "a\n\n  b\n");
    }
}
