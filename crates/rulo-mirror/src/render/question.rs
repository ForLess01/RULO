//! The card that answers an agent's question with a tap instead of the phone's keyboard.
//!
//! It is not modal: typing still goes to the pane, and the daemon checks that the question is
//! still the same one before it sends any key.

use super::*;
use rulo_agents::PendingPrompt;
use rulo_core::ipc::{ClientRequest, SessionView};
use std::time::{Duration, Instant};

/// Screens this wide have a real keyboard and room for the agent's own menu.
const MAX_COLS: usize = 100;
const MIN_COLS: usize = 24;
const MAX_WIDTH: usize = 76;
/// Lines of an answer before it is cut, which `…` then says.
const MAX_ANSWER_LINES: usize = 5;

const ANSWER: &str = "\x1b[0;1;48;2;38;38;50;38;2;244;244;248m";
const ANSWER_NUM: &str = "\x1b[0;1;48;2;38;38;50;38;2;217;119;87m";
const ANSWER_ALT: &str = "\x1b[0;1;48;2;27;27;35;38;2;244;244;248m";
const ANSWER_ALT_NUM: &str = "\x1b[0;1;48;2;27;27;35;38;2;217;119;87m";
const CODE: &str = "\x1b[0;48;2;11;11;14;38;2;147;197;253m";

/// How long a new card ignores taps meant for what was under it.
const ARM_DELAY: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionTap {
    Answer {
        pane_id: String,
        menu: u64,
        id: String,
    },
    Hide,
}

/// Touch target of the card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionHit {
    pub row: usize,
    pub col_start: usize,
    pub col_end: usize,
    pub tap: QuestionTap,
}

/// What the user already did with the question in front of them.
#[derive(Debug, Default)]
pub struct Questions {
    /// Pane and menu on screen, and since when.
    current: Option<(String, u64, Instant)>,
    hidden: bool,
}

impl Questions {
    /// Follows the question on screen; a different one starts afresh.
    pub fn sync(&mut self, question: Option<(&SessionView, &PendingPrompt)>, now: Instant) {
        let same = match (&self.current, question) {
            (Some((pane, menu, _)), Some((s, q))) => *pane == s.pane_id && *menu == q.menu,
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.hidden = false;
            self.current = question.map(|(s, q)| (s.pane_id.clone(), q.menu, now));
        }
    }

    /// Menu whose card stays closed.
    pub fn hidden(&self) -> Option<u64> {
        let (_, menu, _) = self.current.as_ref()?;
        self.hidden.then_some(*menu)
    }

    pub fn show(&mut self) {
        self.hidden = false;
    }

    /// The request for a tap on the card, which closes either way: a second tap must not
    /// answer whatever comes next.
    pub fn tap(
        &mut self,
        hits: &[QuestionHit],
        col: usize,
        row: usize,
        now: Instant,
    ) -> Option<ClientRequest> {
        let (_, _, since) = self.current.as_ref()?;
        if now.duration_since(*since) < ARM_DELAY {
            return None;
        }
        let hit = hits
            .iter()
            .find(|h| h.row == row && (h.col_start..h.col_end).contains(&col))?;
        self.hidden = true;
        match &hit.tap {
            QuestionTap::Hide => None,
            // The daemon checks the question again before it sends any key.
            QuestionTap::Answer { pane_id, menu, id } => Some(ClientRequest::SendNamedKeys {
                pane_id: pane_id.clone(),
                keys: Vec::new(),
                menu_choice: Some((id.clone(), *menu)),
            }),
        }
    }
}

/// The question of the focused pane, when this screen can offer its answers.
pub fn question_of(
    view: Option<&WorkspaceView>,
    (cols, rows): (usize, usize),
) -> Option<(&SessionView, &PendingPrompt)> {
    if cols < MIN_COLS || (cols >= MAX_COLS && !is_phone(cols, rows)) {
        return None;
    }
    let session = view?.focused_session()?;
    let prompt = session.prompt.as_ref()?;
    // While reading history the user is looking at something else.
    let reading = view?
        .visible_panes
        .get(&session.pane_id)
        .is_some_and(|s| s.display_offset > 0);
    (!reading && !prompt.options.is_empty()).then_some((session, prompt))
}

/// Draws the card over the last rows of `lines`. Returns its hit targets and first row, or
/// `None` when the answers do not all fit.
pub(super) fn draw(
    lines: &mut [String],
    cols: usize,
    session: &SessionView,
    prompt: &PendingPrompt,
) -> Option<(Vec<QuestionHit>, usize)> {
    let rows = lines.len();
    let w = cols.min(MAX_WIDTH);
    let cx = (cols - w) / 2;
    let right_pad = cols - cx - w;
    let inner = w - 2;

    let answers: Vec<Vec<String>> = prompt
        .options
        .iter()
        .map(|o| {
            // The detail can be the rest of a label that the agent's own screen wrapped.
            let mut text = wrap(&o.label, inner - 7);
            if !o.detail.is_empty() {
                text.extend(wrap(&o.detail, inner - 7));
            }
            if text.len() > MAX_ANSWER_LINES {
                text.truncate(MAX_ANSWER_LINES);
                if let Some(last) = text.last_mut() {
                    last.push('…');
                }
            }
            text
        })
        .collect();
    let text: Vec<(String, bool)> = prompt
        .lines
        .iter()
        .flat_map(|l| {
            wrap(&l.text, inner - 2)
                .into_iter()
                .map(move |t| (t, l.code))
        })
        .collect();

    // Borders, at least the question itself, and every answer: nothing is offered that the
    // user cannot see.
    let answer_rows: usize = answers.iter().map(Vec::len).sum();
    let minimum = 2 + text.len().min(1) + answer_rows;
    if minimum > rows {
        return None;
    }
    // Fingers need tall buttons, but never at the price of hiding what is being approved:
    // padding inside each button and a gap, only the gap, or neither.
    let more_text = text.len().saturating_sub(1);
    let spare = rows - minimum;
    let extra = [3, 1, 0]
        .into_iter()
        .find(|extra| spare >= answers.len() * extra + more_text)
        .unwrap_or(0);
    let spare = spare - answers.len() * extra;
    let shown = text.len().min(1 + spare);
    let cut = prompt.clipped || shown < text.len();
    let height = 2 + shown + answer_rows + answers.len() * extra;
    let top = rows - height;
    let mut y = top;
    let mut hits = Vec::new();
    let mut put = |y: &mut usize, body: String| {
        lines[*y] = overlay_full_row(cx, &body, right_pad);
        *y += 1;
    };

    let hide = " ✕ Hide ";
    let title = format!(" {} asks ", session.agent.display_name());
    hits.push(QuestionHit {
        row: top,
        col_start: cx + w - 2 - text_width(hide),
        col_end: cx + w,
        tap: QuestionTap::Hide,
    });
    put(&mut y, top_border(&title, Some(hide), w));

    let skip = text.len() - shown;
    for (idx, (line, code)) in text[skip..].iter().enumerate() {
        let style = if *code {
            CODE
        } else if skip + idx + 1 == text.len() {
            CARD_HEADER
        } else {
            CARD_MUTED
        };
        let lead = if idx == 0 && cut { "…" } else { " " };
        let mut body = String::new();
        let used = push_styled_runs(&mut body, &[(CARD_ACCENT, lead), (style, line)], inner);
        put(&mut y, framed_line(&body, w, used, CARD_BG));
    }

    for (idx, (option, label)) in prompt.options.iter().zip(&answers).enumerate() {
        if extra > 0 {
            put(&mut y, framed_line("", w, 0, CARD_BG));
        }
        let button_top = y;
        // Buttons that touch need another way to tell them apart.
        let (face, number_face) = if extra == 0 && idx % 2 == 1 {
            (ANSWER_ALT, ANSWER_ALT_NUM)
        } else {
            (ANSWER, ANSWER_NUM)
        };
        if extra == 3 {
            put(&mut y, framed_line("", w, 0, face));
        }
        let number = option.id.strip_prefix("opt_").unwrap_or("·");
        for (n, part) in label.iter().enumerate() {
            let lead = if n == 0 {
                format!("  {number:<2} ")
            } else {
                "     ".into()
            };
            let mut body = String::new();
            let used = push_styled_runs(&mut body, &[(number_face, &lead), (face, part)], inner);
            put(&mut y, framed_line(&body, w, used, face));
        }
        if extra == 3 {
            put(&mut y, framed_line("", w, 0, face));
        }
        hits.extend((button_top..y).map(|row| QuestionHit {
            row,
            col_start: cx,
            col_end: cx + w,
            tap: QuestionTap::Answer {
                pane_id: session.pane_id.clone(),
                menu: prompt.menu,
                id: option.id.clone(),
            },
        }));
    }
    put(&mut y, bottom_border(w));
    Some((hits, top))
}

/// Breaks `text` at spaces into lines of at most `width` columns; longer words are cut.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = vec![String::new()];
    let mut used = 0;
    for word in text.split_inclusive(' ') {
        if used > 0 && used + text_width(word.trim_end()) > width {
            out.push(String::new());
            used = 0;
        }
        for ch in word.chars() {
            let w = ch.width().unwrap_or(0);
            if used + w > width {
                if ch == ' ' {
                    continue;
                }
                out.push(String::new());
                used = 0;
            }
            if let Some(line) = out.last_mut() {
                line.push(ch);
            }
            used += w;
        }
    }
    out
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::layout::SplitViewMode;
    use crate::render::tests::strip_escapes;
    use crate::test_support::{snapshot, view_with};
    use rulo_agents::{PromptLine, PromptOption};

    pub fn asking(rows: usize) -> WorkspaceView {
        let mut view = view_with(snapshot(&vec!["pane text"; rows], 46));
        let line = |text: &str, code| PromptLine {
            text: text.into(),
            code,
        };
        let option = |n: usize, label: &str| PromptOption {
            id: format!("opt_{n}"),
            label: label.into(),
            detail: String::new(),
        };
        view.sessions[0].status = AgentStatus::Blocked;
        view.sessions[0].prompt = Some(PendingPrompt {
            menu: 77,
            lines: vec![
                line("npm run db:migrate -- --env staging", true),
                line("Apply pending migrations", false),
                line("Do you want to proceed?", false),
            ],
            clipped: false,
            options: vec![
                option(1, "Yes"),
                option(
                    2,
                    "Yes, and don't ask again for npm run commands in this project",
                ),
                option(3, "No"),
            ],
        });
        view
    }

    fn frame(
        view: &WorkspaceView,
        cols: usize,
        rows: usize,
        hidden: Option<u64>,
    ) -> (String, FrameLayout) {
        let layout = ScreenLayout::compute(Some(view), cols, rows - 1, SplitViewMode::Auto);
        let mut r = Renderer {
            hidden_question: hidden,
            ..Default::default()
        };
        let (out, fl) = r.render(Some(view), &layout, cols, rows, false, &mut None);
        (strip_escapes(&out), fl)
    }

    fn answer_rows(fl: &FrameLayout, wanted: &str) -> usize {
        fl.question_hits
            .iter()
            .filter(|h| matches!(&h.tap, QuestionTap::Answer { id, .. } if id == wanted))
            .count()
    }

    #[test]
    fn a_question_offers_every_answer_as_a_tall_button() {
        let (plain, fl) = frame(&asking(39), 46, 40, None);
        assert!(plain.contains("Claude Code asks"), "{plain}");
        assert!(plain.contains("npm run db:migrate -- --env staging"));
        assert!(plain.contains("Do you want to proceed?"));
        assert_eq!(answer_rows(&fl, "opt_1"), 3);
        assert_eq!(answer_rows(&fl, "opt_2"), 4);
        assert_eq!(answer_rows(&fl, "opt_3"), 3);
        assert!(fl.question_hits.iter().any(|h| h.tap
            == QuestionTap::Answer {
                pane_id: "p1".into(),
                menu: 77,
                id: "opt_1".into()
            }));
    }

    #[test]
    fn the_keyboard_being_open_shrinks_the_buttons_not_the_command() {
        let (plain, fl) = frame(&asking(17), 46, 18, None);
        assert!(plain.contains("npm run db:migrate -- --env staging"));
        assert!(
            ["opt_1", "opt_2", "opt_3"]
                .iter()
                .all(|id| answer_rows(&fl, id) > 0)
        );
    }

    #[test]
    fn an_answer_shows_what_the_agent_wrote_under_it() {
        let mut view = asking(39);
        let options = &mut view.sessions[0].prompt.as_mut().unwrap().options;
        options[1].label = "Yes, and don't ask again for npm run db:".into();
        options[1].detail = "migrate commands in this project".into();
        options[2].label = "no ".repeat(200);
        let (plain, _) = frame(&view, 46, 40, None);
        assert!(
            plain.contains("migrate commands in this project"),
            "{plain}"
        );
        assert!(plain.contains("no …"), "{plain}");
    }

    #[test]
    fn answers_that_do_not_all_fit_are_not_offered() {
        let (plain, fl) = frame(&asking(5), 46, 6, None);
        assert!(!plain.contains("asks"), "{plain}");
        assert!(fl.question_hits.is_empty());
    }

    #[test]
    fn a_long_command_says_that_it_is_cut() {
        let mut view = asking(17);
        let prompt = view.sessions[0].prompt.as_mut().unwrap();
        prompt.lines[0].text = "rm -rf build && ".repeat(40);
        let (plain, _) = frame(&view, 46, 18, None);
        assert!(plain.contains('…'), "{plain}");
        assert!(plain.contains("Do you want to proceed?"));
    }

    #[test]
    fn hiding_reading_history_and_wide_screens_leave_the_pane_alone() {
        let (plain, fl) = frame(&asking(39), 46, 40, Some(77));
        assert!(!plain.contains("asks") && fl.question_hits.is_empty());
        assert!(
            fl.status_hits
                .iter()
                .any(|h| h.action == StatusBarAction::ShowQuestion)
        );

        let mut reading = asking(39);
        reading.visible_panes.get_mut("p1").unwrap().display_offset = 5;
        assert!(frame(&reading, 46, 40, None).1.question_hits.is_empty());
        assert!(frame(&asking(39), 120, 40, None).1.question_hits.is_empty());
    }

    #[test]
    fn every_row_of_the_card_fills_the_screen_width() {
        for (cols, rows) in [(24, 30), (46, 40), (46, 18), (90, 30)] {
            let view = asking(rows - 1);
            let session = &view.sessions[0];
            let mut lines = vec![String::from("BLEED"); rows - 1];
            let (_, top) =
                draw(&mut lines, cols, session, session.prompt.as_ref().unwrap()).expect("fits");
            for line in &lines[top..] {
                let plain = strip_escapes(line);
                assert!(!plain.contains("BLEED"));
                assert_eq!(text_width(&plain), cols, "{cols}x{rows}: {plain:?}");
            }
        }
    }

    #[test]
    fn a_tap_answers_once_and_only_after_the_card_settles() {
        let view = asking(39);
        let (_, fl) = frame(&view, 46, 40, None);
        let hit = fl
            .question_hits
            .iter()
            .find(|h| matches!(&h.tap, QuestionTap::Answer { id, .. } if id == "opt_3"))
            .unwrap();
        let start = Instant::now();
        let later = start + Duration::from_secs(1);
        let mut q = Questions::default();
        q.sync(question_of(Some(&view), (46, 40)), start);
        assert!(q.tap(&fl.question_hits, 5, hit.row, start).is_none());
        assert_eq!(q.hidden(), None, "an early tap does nothing at all");
        let sent = q.tap(&fl.question_hits, 5, hit.row, later);
        assert!(
            matches!(&sent, Some(ClientRequest::SendNamedKeys { pane_id, keys, menu_choice })
                if pane_id == "p1" && keys.is_empty()
                    && *menu_choice == Some(("opt_3".into(), 77))),
            "{sent:?}"
        );
        assert_eq!(q.hidden(), Some(77));

        // The next question is offered again.
        let mut next = asking(39);
        next.sessions[0].prompt.as_mut().unwrap().menu = 78;
        q.sync(question_of(Some(&next), (46, 40)), later);
        assert_eq!(q.hidden(), None);
    }

    #[test]
    fn wrapping_keeps_all_the_text() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("", 4), [""]);
    }
}
