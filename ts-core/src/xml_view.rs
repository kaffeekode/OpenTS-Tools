//! Read-only views of XML text for the editor: colour ranges for highlighting and an element tree. Both work on the
//! text as it is (also while it is half typed) and never change it.
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Tag,
    Attribute,
    Value,
    Comment,
}

/// One element of the tree. `start`/`end` are the byte range of its opening tag, `text` the first text directly inside.
#[derive(Debug, Default, PartialEq)]
pub struct Node {
    pub name: String,
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub children: Vec<Node>,
}

/// End (exclusive) of the markup that starts at `from` (a `<`); quoted attribute values may contain `>`.
fn markup_end(b: &[u8], from: usize) -> usize {
    let find = |needle: &[u8]| b[from..].windows(needle.len()).position(|w| w == needle).map_or(b.len(), |p| from + p + needle.len());
    if b[from..].starts_with(b"<!--") {
        return find(b"-->");
    }
    if b[from..].starts_with(b"<![CDATA[") {
        return find(b"]]>");
    }
    let mut quote = 0u8;
    for (i, &c) in b.iter().enumerate().skip(from + 1) {
        match (quote, c) {
            (0, b'"' | b'\'') => quote = c,
            (0, b'>') => return i + 1,
            (q, c) if q == c => quote = 0,
            _ => {}
        }
    }
    b.len()
}

/// Ranges that cover the whole text without gaps, in order.
pub fn highlight(text: &str) -> Vec<(Range<usize>, Kind)> {
    let b = text.as_bytes();
    let mut out: Vec<(Range<usize>, Kind)> = Vec::new();
    let mut push = |r: Range<usize>, k: Kind| {
        if !r.is_empty() {
            out.push((r, k));
        }
    };
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            let e = b[i..].iter().position(|&c| c == b'<').map_or(b.len(), |p| i + p);
            push(i..e, Kind::Text);
            i = e;
            continue;
        }
        let end = markup_end(b, i);
        if b[i..].starts_with(b"<!") {
            push(i..end, Kind::Comment);
            i = end;
            continue;
        }
        // "<name", then attributes and values, then ">"
        let mut p = i + 1;
        while p < end && !b[p].is_ascii_whitespace() && b[p] != b'>' {
            p += 1;
        }
        push(i..p, Kind::Tag);
        while p < end {
            let c = b[p];
            let mut q = p + 1;
            if c == b'"' || c == b'\'' {
                while q < end && b[q] != c {
                    q += 1;
                }
                q = (q + 1).min(end);
                push(p..q, Kind::Value);
            } else if matches!(c, b'/' | b'>' | b'?') {
                push(p..q, Kind::Tag);
            } else {
                while q < end && !matches!(b[q], b'"' | b'\'' | b'/' | b'>' | b'?') {
                    q += 1;
                }
                push(p..q, Kind::Attribute);
            }
            p = q;
        }
        i = end;
    }
    out
}

/// The elements of the text. Unclosed elements are kept, stray closing tags are ignored.
pub fn tree(text: &str) -> Vec<Node> {
    let b = text.as_bytes();
    let mut open: Vec<Node> = vec![Node::default()];
    let close = |open: &mut Vec<Node>| {
        if let Some(n) = open.pop() {
            if let Some(parent) = open.last_mut() {
                parent.children.push(n);
            }
        }
    };
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            let e = b[i..].iter().position(|&c| c == b'<').map_or(b.len(), |p| i + p);
            let t = text[i..e].trim();
            if open.len() > 1 && !t.is_empty() {
                let n = open.last_mut().expect("root stays");
                if n.text.is_empty() {
                    n.text = t.chars().take(80).collect();
                }
            }
            i = e;
            continue;
        }
        let end = markup_end(b, i);
        let inner = &text[i + 1..end];
        if let Some(rest) = inner.strip_prefix('/') {
            let name = rest.trim_end_matches('>').trim();
            if let Some(at) = open.iter().rposition(|n| n.name == name).filter(|&at| at > 0) {
                while open.len() > at {
                    close(&mut open);
                }
            }
        } else if !inner.starts_with(['!', '?']) {
            let name: String = inner.chars().take_while(|c| !c.is_whitespace() && *c != '/' && *c != '>').collect();
            if !name.is_empty() {
                let node = Node { name, start: i, end, ..Default::default() };
                if inner.ends_with("/>") {
                    open.last_mut().expect("root stays").children.push(node);
                } else {
                    open.push(node);
                }
            }
        }
        i = end;
    }
    while open.len() > 1 {
        close(&mut open);
    }
    open.pop().map(|r| r.children).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const X: &str = "<?xml version=\"1.0\"?>\n<a id=\"1>2\"><!-- <x> --><b>Größe</b><c/></a>";

    #[test]
    fn highlight_covers_the_text_without_gaps() {
        for text in [X, "<a", "text < <b x='", "<!-- open"] {
            let h = highlight(text);
            assert_eq!(h.iter().map(|(r, _)| &text[r.clone()]).collect::<String>(), text);
        }
        let h = highlight(X);
        assert!(h.iter().any(|(r, k)| *k == Kind::Value && &X[r.clone()] == "\"1>2\""));
        assert!(h.iter().any(|(r, k)| *k == Kind::Comment && &X[r.clone()] == "<!-- <x> -->"));
    }

    #[test]
    fn tree_nests_and_survives_broken_input() {
        let t = tree(X);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].name, "a");
        assert_eq!(&X[t[0].start..t[0].end], "<a id=\"1>2\">");
        assert_eq!(t[0].children.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["b", "c"]);
        assert_eq!(t[0].children[0].text, "Größe");
        let broken = tree("</z><a><b>");
        assert_eq!(broken[0].children[0].name, "b");
    }
}
