//! Direct messages between two players: who may send, given where the conversation stands.
//!
//! A first message starts a *request*: the sender may send exactly one message until the other side answers.
//! The other side answering (a reply, or accepting) opens the conversation for both. Either side can block;
//! a blocked conversation delivers nothing in either direction.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Accepted,
    Blocked,
}

impl Status {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Blocked => "blocked",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "accepted" => Some(Self::Accepted),
            "blocked" => Some(Self::Blocked),
            _ => None,
        }
    }
}

/// An existing conversation, from the sender's side.
#[derive(Debug, Clone, Copy)]
pub struct Thread {
    pub status: Status,
    /// The sender is the one who started it.
    pub started_by_sender: bool,
    /// The sender is the one who blocked it.
    pub blocked_by_sender: bool,
    /// How many messages the starter has sent so far.
    pub starter_messages: i64,
}

/// What a send does to the conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// No conversation yet: this message starts a request.
    Start,
    /// Allowed, nothing changes.
    Allow,
    /// The other side answers a request: the conversation opens.
    Accept,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The first message went unanswered; wait for the other side.
    AwaitingAccept,
    /// The other side blocked this conversation.
    Blocked,
    /// You blocked it (unblock first).
    YouBlocked,
}

/// May the sender post, given the conversation (`None` if there is none yet)?
pub fn gate(thread: Option<Thread>) -> Result<Verdict, Refusal> {
    let Some(t) = thread else {
        return Ok(Verdict::Start);
    };
    match t.status {
        Status::Accepted => Ok(Verdict::Allow),
        Status::Blocked if t.blocked_by_sender => Err(Refusal::YouBlocked),
        Status::Blocked => Err(Refusal::Blocked),
        Status::Pending if !t.started_by_sender => Ok(Verdict::Accept),
        Status::Pending if t.starter_messages >= 1 => Err(Refusal::AwaitingAccept),
        Status::Pending => Ok(Verdict::Allow),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(status: Status, started: bool, blocked_by_me: bool, sent: i64) -> Option<Thread> {
        Some(Thread {
            status,
            started_by_sender: started,
            blocked_by_sender: blocked_by_me,
            starter_messages: sent,
        })
    }

    #[test]
    fn a_first_message_starts_a_request_and_only_one_may_follow_unanswered() {
        assert_eq!(gate(None), Ok(Verdict::Start));
        // started, nothing sent yet (e.g. the message failed): one more is fine
        assert_eq!(
            gate(thread(Status::Pending, true, false, 0)),
            Ok(Verdict::Allow)
        );
        assert_eq!(
            gate(thread(Status::Pending, true, false, 1)),
            Err(Refusal::AwaitingAccept)
        );
    }

    #[test]
    fn answering_a_request_opens_the_conversation() {
        assert_eq!(
            gate(thread(Status::Pending, false, false, 1)),
            Ok(Verdict::Accept)
        );
        assert_eq!(
            gate(thread(Status::Accepted, true, false, 5)),
            Ok(Verdict::Allow)
        );
        assert_eq!(
            gate(thread(Status::Accepted, false, false, 5)),
            Ok(Verdict::Allow)
        );
    }

    #[test]
    fn blocking_stops_both_directions_and_says_who_did_it() {
        assert_eq!(
            gate(thread(Status::Blocked, true, true, 3)),
            Err(Refusal::YouBlocked)
        );
        assert_eq!(
            gate(thread(Status::Blocked, true, false, 3)),
            Err(Refusal::Blocked)
        );
        assert_eq!(
            gate(thread(Status::Blocked, false, false, 3)),
            Err(Refusal::Blocked)
        );
    }

    #[test]
    fn statuses_round_trip() {
        for s in [Status::Pending, Status::Accepted, Status::Blocked] {
            assert_eq!(Status::parse(s.as_str()), Some(s));
        }
        assert_eq!(Status::parse("nope"), None);
    }
}
