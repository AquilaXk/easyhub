//! The loopback sign-in callback page carries the ribbon brand master, not the old monochrome glyph.

use easyhub_core_api::domain::login_page::{error_html, success_html};

const MASTER: &str = include_str!("../../../../../design/brand/easyhub-ribbon.svg");

#[test]
fn success_and_failure_pages_inline_the_ribbon_brand_master() {
    for html in [success_html("GitHub"), error_html("denied")] {
        assert!(html.contains(&format!("<div class=\"logo\">{MASTER}</div>")), "login page inlines the ribbon master byte for byte");
        assert!(html.contains("id=\"main-grad\"") && html.contains("id=\"mid-grad\""), "ribbon gradients");
        assert!(html.contains("aria-label=\"EasyHub ribbon\""), "ribbon label");
        assert!(!html.contains("M32.37") && !html.contains("viewBox=\"10 14.8 76 66.4\"") && !html.contains("currentColor"), "no old monochrome glyph");
    }
}
