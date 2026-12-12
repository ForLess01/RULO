use super::*;

pub(super) fn draw_sidebar(f: &mut Frame<'_>) {
    if !f.inp.chrome.sidebar_expanded {
        compact_rail::draw_compact_rail(f);
    } else if f.sidebar_w > 0.0 {
        expanded_sidebar::draw_expanded_sidebar(f);
    }
}
