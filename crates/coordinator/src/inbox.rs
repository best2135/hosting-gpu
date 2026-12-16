//! Messages addressed to a member go to that member's own agent: the agent
//! daemon on one of their online machines hands them to their T3 Code. A
//! message waits, undelivered, until one of those machines takes it.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use protocol::{ChatMessage, Member, UserLogin};
use tokio::{sync::Notify, time::Instant};
use tracing::{error, warn};

use crate::{
    hub::{AgentRequestError, Hub, now_ms},
    registry::HostRequestError,
    store::Store,
};

/// How often undelivered messages are offered again, such as to a machine
/// that just came online, and how long a recipient whose agent failed a
/// delivery is left alone, so a machine without T3 Code is not asked every sweep.
#[derive(Clone, Copy)]
pub struct Pace {
    pub sweep: Duration,
    pub retry_after_failure: Duration,
}

pub const PACE: Pace = Pace {
    sweep: Duration::from_secs(10),
    retry_after_failure: Duration::from_secs(60),
};

enum Attempt {
    InFlight,
    RetryAt(Instant),
}

#[derive(Clone)]
struct Deliveries {
    store: Store,
    hub: Hub,
    wake: Arc<Notify>,
    pace: Pace,
    attempts: Arc<Mutex<HashMap<UserLogin, Attempt>>>,
}

/// Delivers undelivered messages until the coordinator stops. `wake` makes it
/// look now instead of at the next sweep.
pub fn spawn(store: Store, hub: Hub, wake: Arc<Notify>, pace: Pace) {
    let deliveries = Deliveries {
        store,
        hub,
        wake,
        pace,
        attempts: Arc::default(),
    };
    tokio::spawn(async move {
        loop {
            deliveries.sweep().await;
            tokio::select! {
                () = deliveries.wake.notified() => {}
                () = tokio::time::sleep(deliveries.pace.sweep) => {}
            }
        }
    });
}

impl Deliveries {
    async fn sweep(&self) {
        let pending = match self.store.undelivered().await {
            Ok(pending) => pending,
            Err(error) => {
                error!("reading undelivered messages: {error}");
                return;
            }
        };
        let mut by_recipient: HashMap<UserLogin, Vec<ChatMessage>> = HashMap::new();
        for message in pending {
            if let Some(to) = message.to.clone() {
                by_recipient.entry(to).or_default().push(message);
            }
        }
        for (recipient, messages) in by_recipient {
            {
                let mut attempts = self.attempts.lock().expect("attempts lock");
                match attempts.get(&recipient) {
                    Some(Attempt::InFlight) => continue,
                    Some(Attempt::RetryAt(at)) if Instant::now() < *at => continue,
                    _ => {}
                }
                attempts.insert(recipient.clone(), Attempt::InFlight);
            }
            let deliveries = self.clone();
            tokio::spawn(async move { deliveries.deliver(recipient, messages).await });
        }
    }

    async fn deliver(&self, recipient: UserLogin, messages: Vec<ChatMessage>) {
        let Some(through) = messages.last().map(|message| message.id) else {
            return;
        };
        let retry = match self.hub.deliver_inbox(recipient.clone(), messages).await {
            Ok(()) => match self
                .store
                .mark_delivered(&recipient, through, now_ms())
                .await
            {
                Ok(()) => {
                    // More may have arrived while this delivery ran.
                    self.wake.notify_one();
                    None
                }
                Err(error) => {
                    error!(
                        recipient = recipient.0,
                        "marking messages delivered: {error}"
                    );
                    Some(Instant::now() + self.pace.retry_after_failure)
                }
            },
            // The next sweep tries again, and finds a machine once one is online.
            Err(AgentRequestError::Host(HostRequestError::Offline)) => None,
            Err(error) => {
                warn!(recipient = recipient.0, ?error, "inbox delivery failed");
                Some(Instant::now() + self.pace.retry_after_failure)
            }
        };
        let mut attempts = self.attempts.lock().expect("attempts lock");
        match retry {
            Some(at) => attempts.insert(recipient, Attempt::RetryAt(at)),
            None => attempts.remove(&recipient),
        };
    }
}

/// The member `name` means: a login, the part of one before `@`, or a display
/// name, ignoring case. Says why when none or several match.
pub fn resolve_member(members: &[Member], name: &str) -> Result<UserLogin, String> {
    let name = name.trim().trim_start_matches('@');
    let local = |login: &UserLogin| login.0.split('@').next().unwrap_or_default().to_owned();
    let tests: [&dyn Fn(&Member) -> bool; 3] = [
        &|member| member.login.0.eq_ignore_ascii_case(name),
        &|member| local(&member.login).eq_ignore_ascii_case(name),
        &|member| member.display_name.eq_ignore_ascii_case(name),
    ];
    for test in tests {
        let found: Vec<&Member> = members.iter().filter(|member| test(member)).collect();
        match found.as_slice() {
            [] => {}
            [member] => return Ok(member.login.clone()),
            several => {
                let logins: Vec<&str> = several.iter().map(|member| &*member.login.0).collect();
                return Err(format!(
                    "{name:?} could be {}; use the full login.",
                    logins.join(" or ")
                ));
            }
        }
    }
    let logins: Vec<&str> = members.iter().map(|member| &*member.login.0).collect();
    Err(format!(
        "No member is called {name:?}. Members: {}.",
        logins.join(", ")
    ))
}

/// The first `@name` in `text` that names a member, as [`resolve_member`]
/// reads it. Not inside a word or an email address.
pub fn mentioned_member(members: &[Member], text: &str) -> Option<UserLogin> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let handle = |c: char| word(c) || matches!(c, '.' | '-' | '@');
    text.match_indices('@')
        .filter(|(at, _)| !text[..*at].chars().next_back().is_some_and(word))
        .filter_map(|(at, _)| {
            let rest = &text[at + 1..];
            let end = rest.find(|c: char| !handle(c)).unwrap_or(rest.len());
            let name = rest[..end].trim_end_matches(['.', '-', '@']);
            (!name.is_empty() && !name.eq_ignore_ascii_case("t3")).then_some(name)
        })
        .find_map(|name| resolve_member(members, name).ok())
}

#[cfg(test)]
mod tests {
    use protocol::{CoordinatorMessage, Me};

    use super::*;
    use crate::{
        hub::tests::{hello, start},
        registry::tests::{alice, bob, host_id},
        store::Draft,
    };

    fn member(login: &str, display_name: &str) -> Member {
        Member {
            login: UserLogin(login.into()),
            display_name: display_name.into(),
            profile_pic_url: None,
            first_seen_ms: 0,
            last_seen_ms: 0,
        }
    }

    #[test]
    fn members_are_addressed_by_login_local_part_or_display_name() {
        let members = [
            member("dhruv@github", "Dhruv K"),
            member("joshua@github", "Josh"),
            member("joshua@gmail.com", "Joshua G"),
        ];
        let login = |name: &str| resolve_member(&members, name).map(|login| login.0);
        assert_eq!(login("dhruv").unwrap(), "dhruv@github");
        assert_eq!(login("@DHRUV@github").unwrap(), "dhruv@github");
        assert_eq!(login("josh").unwrap(), "joshua@github");
        assert_eq!(login("joshua@gmail.com").unwrap(), "joshua@gmail.com");
        assert!(login("joshua").unwrap_err().contains("use the full login"));
        assert!(login("mallory").unwrap_err().starts_with("No member"));

        let mentioned = |text: &str| mentioned_member(&members, text).map(|login| login.0);
        assert_eq!(
            mentioned("@dhruv your box is ready.").as_deref(),
            Some("dhruv@github")
        );
        assert_eq!(
            mentioned("@t3 and @mallory, then @josh").as_deref(),
            Some("joshua@github")
        );
        assert_eq!(mentioned("mail dhruv@github"), None);
        assert_eq!(mentioned("no tag here"), None);
    }

    async fn post_to(store: &Store, from: &UserLogin, to: &UserLogin, text: &str) -> ChatMessage {
        let me = Me {
            login: from.clone(),
            display_name: from.0.clone(),
            profile_pic_url: None,
        };
        let draft = Draft {
            text,
            to: Some(to),
            from_agent: true,
            ..Draft::default()
        };
        store
            .insert_chat_message(Some(&me), draft, 0)
            .await
            .unwrap()
    }

    /// Waits for the delivery loop to hand the agent a batch.
    async fn next_delivery(
        agent: &mut tokio::sync::mpsc::Receiver<CoordinatorMessage>,
    ) -> (uuid::Uuid, Vec<String>) {
        loop {
            let message = tokio::time::timeout(Duration::from_secs(5), agent.recv())
                .await
                .expect("a delivery within the sweep")
                .expect("agent queue open");
            if let CoordinatorMessage::DeliverInbox {
                request_id,
                messages,
            } = message
            {
                return (request_id, messages.into_iter().map(|m| m.text).collect());
            }
        }
    }

    const TEST_PACE: Pace = Pace {
        sweep: Duration::from_millis(50),
        retry_after_failure: Duration::from_millis(400),
    };
    const SWEEP: Duration = TEST_PACE.sweep;

    #[tokio::test]
    async fn a_message_waits_for_a_machine_of_its_recipient_then_is_delivered_once() {
        let (hub, _) = start("inbox").await;
        let store = hub.store.clone();
        let wake = Arc::new(Notify::new());
        spawn(store.clone(), hub.clone(), wake.clone(), TEST_PACE);

        // Bob's machine is online, but the message is for Alice, who has none.
        let (_, mut bobs_agent, result) = hello(&hub, bob(), host_id(2)).await;
        result.unwrap();
        let first = post_to(&store, &bob(), &alice(), "please run the tests").await;
        wake.notify_one();
        tokio::time::sleep(SWEEP * 3).await;
        let undelivered = store.undelivered_from(&bob()).await.unwrap();
        assert_eq!(undelivered, std::slice::from_ref(&first));
        assert!(
            std::iter::from_fn(|| bobs_agent.try_recv().ok())
                .all(|message| !matches!(message, CoordinatorMessage::DeliverInbox { .. }))
        );

        // Alice's machine comes online and gets it within a sweep.
        let (conn, mut alices_agent, result) = hello(&hub, alice(), host_id(1)).await;
        result.unwrap();
        let (request_id, texts) = next_delivery(&mut alices_agent).await;
        assert_eq!(texts, ["please run the tests"]);
        // Nothing more is offered while the agent works on it.
        post_to(&store, &bob(), &alice(), "and the lints").await;
        wake.notify_one();
        tokio::time::sleep(SWEEP * 2).await;
        assert!(alices_agent.try_recv().is_err());

        hub.inbox_result(conn, request_id, Ok(())).await;
        let (request_id, texts) = next_delivery(&mut alices_agent).await;
        assert_eq!(texts, ["and the lints"]);
        hub.inbox_result(conn, request_id, Ok(())).await;
        tokio::time::sleep(SWEEP).await;
        assert_eq!(store.undelivered_from(&bob()).await.unwrap(), []);
        let delivered = store.inbox(&alice(), None).await.unwrap().messages;
        assert!(
            delivered
                .iter()
                .all(|message| message.delivered_at_ms.is_some())
        );
        assert_eq!(delivered.len(), 2);
        tokio::time::sleep(SWEEP * 3).await;
        assert!(alices_agent.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_refused_delivery_stays_undelivered_and_is_retried_later() {
        let (hub, _) = start("inbox-refused").await;
        let store = hub.store.clone();
        let wake = Arc::new(Notify::new());
        spawn(store.clone(), hub.clone(), wake.clone(), TEST_PACE);
        let (conn, mut agent, result) = hello(&hub, alice(), host_id(1)).await;
        result.unwrap();
        let message = post_to(&store, &bob(), &alice(), "hello").await;
        wake.notify_one();
        let (request_id, _) = next_delivery(&mut agent).await;
        hub.inbox_result(conn, request_id, Err("T3 Code is not running".into()))
            .await;
        tokio::time::sleep(SWEEP * 2).await;
        assert_eq!(store.undelivered_from(&bob()).await.unwrap(), [message]);
        assert!(agent.try_recv().is_err());

        let (request_id, texts) = next_delivery(&mut agent).await;
        assert_eq!(texts, ["hello"]);
        hub.inbox_result(conn, request_id, Ok(())).await;
        tokio::time::sleep(SWEEP).await;
        assert_eq!(store.undelivered_from(&bob()).await.unwrap(), []);
    }

    #[tokio::test]
    async fn inbox_prefers_a_host_reporting_a_build_over_an_older_agent() {
        use protocol::RunningBuild;
        use tokio::sync::mpsc::channel;

        use crate::registry::{AGENT_QUEUE, Hello, tests::spec};

        let (hub, _) = start("inbox-prefer-modern").await;
        let store = hub.store.clone();
        let wake = Arc::new(Notify::new());
        spawn(store.clone(), hub.clone(), wake.clone(), TEST_PACE);

        // Lower HostId runs a legacy agent (no build metadata); higher HostId
        // runs a newer build.
        let (_, mut old_agent, result) = hello(&hub, alice(), host_id(1)).await;
        result.unwrap();

        let conn_new = hub.new_conn();
        let (tx_new, mut new_agent) = channel(AGENT_QUEUE);
        let mut modern_spec = spec("modern");
        modern_spec.build = Some(RunningBuild {
            target: "x86_64-pc-windows-msvc".into(),
            sha256: "abc123".into(),
            auto_update: true,
            rejected: Vec::new(),
        });
        hub.hello(
            conn_new,
            Hello {
                owner: alice(),
                host_id: host_id(2),
                spec: modern_spec,
                paused: false,
                peer_ip: std::net::Ipv4Addr::UNSPECIFIED.into(),
            },
            tx_new,
        )
        .await
        .unwrap();

        post_to(&store, &bob(), &alice(), "please update mcp").await;
        wake.notify_one();

        let (request_id, texts) = next_delivery(&mut new_agent).await;
        assert_eq!(texts, ["please update mcp"]);
        hub.inbox_result(conn_new, request_id, Ok(())).await;
        tokio::time::sleep(SWEEP).await;
        assert_eq!(store.undelivered_from(&bob()).await.unwrap(), []);
        assert!(
            std::iter::from_fn(|| old_agent.try_recv().ok())
                .all(|message| !matches!(message, CoordinatorMessage::DeliverInbox { .. }))
        );
    }

    #[tokio::test]
    async fn inbox_falls_back_to_another_online_host_when_the_first_refuses() {
        let (hub, _) = start("inbox-fallback").await;
        let store = hub.store.clone();
        let wake = Arc::new(Notify::new());
        spawn(store.clone(), hub.clone(), wake.clone(), TEST_PACE);

        let (conn1, mut agent1, result1) = hello(&hub, alice(), host_id(1)).await;
        result1.unwrap();
        let (conn2, mut agent2, result2) = hello(&hub, alice(), host_id(2)).await;
        result2.unwrap();

        post_to(&store, &bob(), &alice(), "hello fallback").await;
        wake.notify_one();

        let (req1, texts1) = next_delivery(&mut agent1).await;
        assert_eq!(texts1, ["hello fallback"]);
        hub.inbox_result(conn1, req1, Err("t3 not found".into()))
            .await;

        let (req2, texts2) = next_delivery(&mut agent2).await;
        assert_eq!(texts2, ["hello fallback"]);
        hub.inbox_result(conn2, req2, Ok(())).await;
        tokio::time::sleep(SWEEP).await;
        assert_eq!(store.undelivered_from(&bob()).await.unwrap(), []);
    }
}
