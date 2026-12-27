//! What an agent writes is Markdown, which a phone shows as HTML and a list in plain words.

use markdown::mdast::Node;
use markdown::{CompileOptions, Constructs, Options, ParseOptions};

/// How much of an agent's last words a list has room for.
const LETTERS: usize = 280;

/// HTML that holds nothing but what this makes: tags an agent writes are words, and links lead to the web only. A picture
/// would tell whoever has it that it was looked at, so it is its words too.
fn options() -> Options {
    let constructs = Constructs { html_flow: false, html_text: false, label_start_image: false, ..Constructs::gfm() };
    Options {
        parse: ParseOptions { constructs, ..ParseOptions::gfm() },
        compile: CompileOptions {
            allow_dangerous_html: false,
            allow_dangerous_protocol: false,
            ..CompileOptions::gfm()
        },
    }
}

pub(super) fn html(words: &str) -> String {
    let html = markdown::to_html_with_options(words, &options()).unwrap_or_default();
    // A table may be wider than the phone, and is scrolled by itself then.
    html.replace("<table>", "<div class=\"wide\"><table>").replace("</table>", "</table></div>")
}

/// The words alone, without code and tables, as far as there is room.
pub(super) fn plain(words: &str) -> String {
    let mut all = String::new();
    if let Ok(root) = markdown::to_mdast(words, &options().parse) {
        gather(&root, &mut all);
    }
    let all = all.split_whitespace().collect::<Vec<_>>().join(" ");
    match all.char_indices().nth(LETTERS) {
        Some((end, _)) => format!("{}…", all[..end].rsplit_once(' ').map_or(&all[..end], |(whole, _)| whole)),
        None => all,
    }
}

fn gather(node: &Node, all: &mut String) {
    match node {
        Node::Text(text) => all.push_str(&text.value),
        Node::InlineCode(code) => all.push_str(&code.value),
        Node::Code(_) | Node::Table(_) => {}
        _ => {
            node.children().into_iter().flatten().for_each(|child| gather(child, all));
            if matches!(node, Node::Paragraph(_) | Node::Heading(_) | Node::Break(_)) {
                all.push(' ');
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_an_agent_writes_becomes_a_tag_or_a_script() {
        let words = "<img src=x onerror=alert(1)> <script>alert(1)</script>\n\n<div onclick=x>\nhi\n</div>\n\n[a](javascript:alert(1)) ![b](https://example.com/b.png) `<b>`";
        let html = html(words);
        for tag in ["<img", "<script", "<div onclick", "javascript:", "<b>"] {
            assert!(!html.contains(tag), "{tag} in {html}");
        }
        assert!(html.contains("&lt;script&gt;"));
    }

    #[test]
    fn tables_and_code_are_shown_and_links_lead_to_the_web() {
        let html = html(
            "| a | b |\n| - | - |\n| 1 | 2 |\n\n```rust\nlet x = 1;\n```\n\n[docs](https://example.com) and ~~old~~",
        );
        assert!(html.contains("<div class=\"wide\"><table>") && html.contains("</table></div>"), "{html}");
        assert!(html.contains("<code class=\"language-rust\">let x = 1;"), "{html}");
        assert!(html.contains("<a href=\"https://example.com\">docs</a>") && html.contains("<del>old</del>"), "{html}");
    }

    #[test]
    fn a_list_has_the_first_words_without_code_and_tables() {
        let words = "**All of it works**, with `cargo test`.\n\n## Then\n\n- one\n- two\n\n```\ncode\n```\n\n| a |\n| - |\n| 1 |";
        assert_eq!(plain(words), "All of it works, with cargo test. Then one two");
        let long = plain(&"word ".repeat(100));
        assert!(long.ends_with("word…") && long.chars().count() <= LETTERS + 1, "{long}");
    }
}
