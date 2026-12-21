//! The day popup's keys: the swaps and the parked offer, which stay in the popup, the one
//! request Enter sends, and what moa's answer does.

use moa_core::op::{Done, Op};

use super::pick_keys;
use super::{Out, Panel};
use crate::ctx::Ctx;
use crate::data::Data;
use crate::keys::Key;
use crate::views::day::{self, Face, Shown};

impl Panel {
    /// The popup's keys. While a request waits only Esc does anything; Esc and Ctrl-g close
    /// (Ctrl-c comes as an interrupt, [`Panel::interrupt`]). With a draft or an accepted plan,
    /// `1`-`3` swap a line, `a` flips the offer, Enter accepts and `n` says no plan today (not
    /// once accepted); with none, Enter asks moa for one. A swap or a flip clears what was said.
    pub(super) fn day_key(&mut self, k: Key, data: &Data, ctx: &Ctx) -> Vec<Out> {
        if self.ui.day.busy {
            return match k {
                Key::Esc => vec![Out::Close],
                _ => Vec::new(),
            };
        }
        if pick_keys::closes(k) {
            return vec![Out::Close];
        }
        match day::face(data, ctx.today) {
            Face::Plan(shown) => self.plan_key(k, data, ctx, &shown),
            Face::Ask if k == Key::Enter => vec![Out::Send(Op::ConsoleCommand {
                line: "/plan".to_string(),
            })],
            _ => Vec::new(),
        }
    }

    fn plan_key(&mut self, k: Key, data: &Data, ctx: &Ctx, shown: &Shown) -> Vec<Out> {
        let form = &mut self.ui.day;
        let day = ctx.today.to_string();
        match k {
            Key::Char(c @ '1'..='3') => {
                let slot = usize::from(c as u8 - b'1');
                let before = form.slots.clone();
                day::swap(form, data, ctx.today, slot);
                if form.slots != before {
                    form.changed = true;
                    form.said = None;
                }
            }
            Key::Char('a') if shown.base.offer.is_some() => {
                form.offer = !form.offer;
                form.changed = true;
                form.said = None;
            }
            Key::Enter => {
                form.busy = true;
                form.said = None;
                return vec![Out::Send(Op::PlanAccept {
                    day,
                    seen: shown.base.at.0,
                    lines: form.slots.iter().flatten().map(|t| t.0).collect(),
                    offer: form.offer,
                })];
            }
            Key::Char('n') if !shown.accepted => {
                form.busy = true;
                form.said = None;
                return vec![Out::Send(Op::PlanNone { day })];
            }
            _ => {}
        }
        Vec::new()
    }

    /// moa's answer to the request: `Ok` closes the popup; a refusal is the last line, and
    /// the row is taken as it now is (the next frame makes the slots again).
    pub(super) fn day_replied(&mut self, result: Result<Done, String>) -> Option<Out> {
        let form = &mut self.ui.day;
        match result {
            Ok(_) => Some(Out::Close),
            Err(why) => {
                form.said = Some(why);
                form.from = None;
                None
            }
        }
    }
}
