//! The pairings of this run, from the engine's events: which are under way, for opening the engine again
//! would end them, and what a window that was not there has still to be told.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hf_core::api::{Core, Event, EventSink, PairFailure, PairingStep};

/// How far a pairing went.
enum Step {
    /// Its code or its link is shown, it is being joined, or it was answered "No".
    Open,
    /// The pictures are up: the step that brought them.
    Asked(PairingStep),
    /// It was answered "Yes".
    Answered,
    /// It ended after the "Yes" with no window to say so: how.
    Unsaid(PairingStep),
    /// An invitation by link that ran out, or was opened and nobody here saw it: Home shows it until it is
    /// put away.
    Expired,
    /// It ended, maybe before [`Pairings::started`] was told of it.
    Ended,
}

#[derive(Default)]
struct Memory {
    steps: HashMap<String, Step>,
    /// What the user typed for each invitation by link: the engine forgets it once the link is opened.
    names: HashMap<String, String>,
    /// Those this side joined; it invited to the others.
    joined: HashSet<String>,
    /// There is a page that hears the events by itself.
    page: bool,
}

/// The pairings of this run, by id.
#[derive(Clone, Default)]
pub struct Pairings(Arc<Mutex<Memory>>);

/// What a page that has just come up has to know of the pairings.
#[derive(Default)]
pub struct News {
    /// Those answered "Yes" whose end no page has said.
    pub answered: Vec<String>,
    /// The questions that wait, and the ends of those answered; whether this side invited.
    pub steps: Vec<(String, PairingStep, bool)>,
    /// The invitations that ran out, with the name typed for each.
    pub expired: Vec<(String, String)>,
}

impl Pairings {
    fn memory(&self) -> MutexGuard<'_, Memory> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, id: &str, step: Step) {
        self.memory().steps.insert(id.to_owned(), step);
    }

    /// The user began `id`: what it shows comes later.
    pub fn started(&self, id: &str) {
        let mut memory = self.memory();
        memory.steps.entry(id.to_owned()).or_insert(Step::Open);
    }

    /// The user left `id`, which the engine does not say, or put it away.
    pub fn cancelled(&self, id: &str) {
        self.set(id, Step::Ended);
    }

    /// The user answered the question of `id`. After a "No" its end is no news.
    pub fn answered(&self, id: &str, accepted: bool) {
        self.set(id, if accepted { Step::Answered } else { Step::Open });
    }

    /// This side joins with what the other one showed.
    pub fn joined(&self, id: &str) {
        self.memory().joined.insert(id.to_owned());
    }

    /// The invitation by link `id` is for `name`.
    pub fn named(&self, id: String, name: String) {
        self.memory().names.insert(id, name);
    }

    /// The name typed for the invitation by link `id`, also once it is opened.
    #[must_use]
    pub fn name(&self, id: &str) -> Option<String> {
        self.memory().names.get(id).cloned()
    }

    /// The window is gone: what ends from now on waits for the next one.
    pub fn window_gone(&self) {
        self.memory().page = false;
    }

    /// For a page that listens already: from now on it hears the rest. An end is given once.
    #[must_use]
    pub fn news(&self) -> News {
        let mut memory = self.memory();
        memory.page = true;
        let mut news = News::default();
        let Memory {
            steps,
            names,
            joined,
            ..
        } = &mut *memory;
        for (id, step) in steps {
            let inviter = !joined.contains(id);
            match step {
                Step::Asked(asked) => news.steps.push((id.clone(), asked.clone(), inviter)),
                Step::Answered => news.answered.push(id.clone()),
                Step::Unsaid(end) => {
                    news.answered.push(id.clone());
                    news.steps.push((id.clone(), end.clone(), inviter));
                    *step = Step::Ended;
                }
                Step::Expired => {
                    let name = names.get(id).cloned().unwrap_or_default();
                    news.expired.push((id.clone(), name));
                }
                Step::Open | Step::Ended => {}
            }
        }
        news
    }

    /// Whether opening `core` again would end one. An invitation by link that only waits for its
    /// person outlives it.
    #[must_use]
    pub fn any(&self, core: &Core) -> bool {
        let waiting = core.invitations();
        self.memory().steps.iter().any(|(id, step)| match step {
            Step::Open => !waiting.iter().any(|i| i.id == *id),
            Step::Asked(_) | Step::Answered => true,
            Step::Unsaid(_) | Step::Expired | Step::Ended => false,
        })
    }

    /// `events`, heard here first.
    #[must_use]
    pub fn hearing(&self, events: Arc<dyn EventSink>) -> Arc<dyn EventSink> {
        Arc::new(Hearing(self.clone(), events))
    }

    fn ended(&self, id: &str, end: &PairingStep) {
        let mut memory = self.memory();
        let answered = matches!(memory.steps.get(id), Some(Step::Answered));
        // Opened with no window there to ask, and given up by the other side: it is as over.
        let unseen = !memory.page && matches!(memory.steps.get(id), Some(Step::Asked(_)));
        let expired = matches!(end, PairingStep::Failed(PairFailure::Expired))
            || unseen && matches!(end, PairingStep::Failed(PairFailure::Timeout));
        let step = if answered && !memory.page {
            Step::Unsaid(end.clone())
        } else if expired && !answered && memory.names.contains_key(id) {
            Step::Expired
        } else {
            Step::Ended
        };
        memory.steps.insert(id.to_owned(), step);
    }
}

struct Hearing(Pairings, Arc<dyn EventSink>);

impl EventSink for Hearing {
    fn on_event(&self, mut event: Event) {
        if let Event::Pairing { id, step } = &mut event {
            // The one who joins says the name of their device: the user knows them by the typed one.
            if let PairingStep::Emojis {
                peer_name: name, ..
            }
            | PairingStep::Paired { name } = step
                && let Some(typed) = self.0.name(id)
            {
                *name = typed;
            }
            match step {
                PairingStep::ShowLink(_) | PairingStep::ShowCode(_) => self.0.started(id),
                PairingStep::Emojis { .. } => self.0.set(id, Step::Asked(step.clone())),
                PairingStep::Paired { .. } | PairingStep::Failed(_) => self.0.ended(id, step),
            }
        }
        self.1.on_event(event);
    }
}
