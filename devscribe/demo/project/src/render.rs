use pulldown_cmark::{Options, Parser, html};

use crate::page::Page;

const LAYOUT: &str = include_str!("../templates/page.html");

/// Renders a page's Markdown and drops it into the layout template.
pub fn render_page(page: &Page, site_title: &str) -> String {
    let parser = Parser::new_ext(&page.body, Options::ENABLE_TABLES);
    let mut content = String::with_capacity(page.body.len() * 2);
    html::push_html(&mut content, parser);
    LAYOUT
        .replace("{{ title }}", &page.title)
        .replace("{{ site }}", site_title)
        .replace("{{ content }}", &content)
}
