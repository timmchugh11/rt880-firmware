//! What the rows of a page's own options do (hold MENU on it; Ferrite's screens/opts.rs, MENU-25): the lists are in
//! [`crate::menu`]. The page is the one on top again as they do it.
use crate::menu::Do;
use crate::aprs::Call;
use crate::msgs::{at, say, state, st};
use crate::text::{self, TextFor};
use crate::zones::{ask, Ask};
use crate::{heard, keep, msgs, App, Screen};
use ferrite_ui::text::Buf;

/// The station the page is about: a contact, or one heard.
fn who(app: &App) -> Option<Call> {
    if app.cur().s == Screen::Contacts { keep::contact(app, app.cur().sel as usize).map(|c| c.0) } else { heard::at(app).map(|s| s.call) }
}

/// Its code is on a page of the SPI flash, as the pages' own is.
#[inline(never)]
pub(crate) fn act(app: &mut App, from: &[u8], _: &mut [u8]) -> Option<usize> {
    act_on(app, *EVERY.get(*from.first()? as usize)?);
    Some(0)
}

/// By number.
const EVERY: [Do; 13] = [
    Do::ClearHeard, Do::BeaconNow, Do::WriteMsg, Do::ReadAll, Do::DeleteAll, Do::Stop, Do::Again, Do::Delete, Do::DeleteChat, Do::Rename,
    Do::DeleteContact, Do::Station, Do::Message,
];
const _: () = {
    let mut i = 0;
    while i < EVERY.len() {
        assert!(EVERY[i] as usize == i);
        i += 1;
    }
};

fn act_on(app: &mut App, d: Do) {
    match d {
        Do::ClearHeard => return ask(app, Ask::Heard),
        Do::WriteMsg => return msgs::compose(app, b""),
        Do::ReadAll => {
            msgs::read_all(app, b"");
            return;
        }
        Do::DeleteAll => return ask(app, Ask::Messages),
        Do::BeaconNow => {
            if let Err((head, why)) = msgs::beacon_now(app) {
                app.note_buf(head, why.as_bytes());
            }
            return;
        }
        Do::Rename | Do::DeleteContact | Do::Station | Do::Message => {
            if let Some(c) = who(app) {
                return with(app, d, &c);
            }
        }
        Do::Stop | Do::Again | Do::Delete | Do::DeleteChat => {
            if let Some(m) = at(app) {
                // APRS-13.2: one of ours still on its way can be stopped, one that isn't sent again
                let going = matches!(state(app, &m).0, st::WAITING | st::TRYING);
                match d {
                    Do::Stop if going => {
                        msgs::stop(app, m.peer.as_bytes(), m.text.as_bytes());
                        return say(app, b"Sending stopped", m.peer.as_bytes());
                    }
                    Do::Again if m.flags == 0 && !going => return msgs::again(app, &m),
                    Do::Stop | Do::Again => return app.note(if d == Do::Stop { "Stop sending" } else { "Send again" }, if m.flags != 0 { "not one of yours" } else if going { "it is being sent" } else { "it isn't being sent" }),
                    Do::Delete => {
                        msgs::delete(app, &m);
                        return say(app, b"Message deleted", m.peer.as_bytes());
                    }
                    _ => return msgs::delete_chat(app, &m.peer),
                }
            }
        }
    }
    app.note("Not done", "nothing selected");
}

fn with(app: &mut App, d: Do, c: &Call) {
    match d {
        Do::Message => msgs::compose(app, c.as_bytes()),
        // the callsign waits where a message's does
        Do::Rename => {
            app.msgs.to = *c;
            let name = keep::name_of(app, c.as_bytes()).unwrap_or(Buf::new());
            text::open(app, TextFor::ContactName, name.as_bytes());
        }
        Do::DeleteContact => {
            app.msgs.to = *c;
            app.keep.ask = keep::DELETE;
        }
        _ => match heard::find(app, c.as_bytes()) {
            Some(i) => {
                app.go(Screen::Station);
                app.set_sel(i);
            }
            None => say(app, c.as_bytes(), b"not in the heard list"),
        },
    }
}
