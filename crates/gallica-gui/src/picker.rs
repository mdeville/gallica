//! The file dialogs of the system, which answer later.

use std::future::Future;
use std::sync::mpsc;

/// A dialog that may be open, and what it is for.
pub struct Picker<T> {
    answer: Option<mpsc::Receiver<Option<T>>>,
}

impl<T> Default for Picker<T> {
    fn default() -> Self {
        Picker { answer: None }
    }
}

impl<T: Send + 'static> Picker<T> {
    /// Waits for `dialog` beside the rest. It replaces the one before.
    pub fn open(
        &mut self,
        handle: &tokio::runtime::Handle,
        dialog: impl Future<Output = Option<T>> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        handle.spawn(async move {
            let _ = tx.send(dialog.await);
        });
        self.answer = Some(rx);
    }

    /// `true` while the user chooses.
    pub fn is_open(&self) -> bool {
        self.answer.is_some()
    }

    /// What was chosen, once. To call at every frame.
    pub fn take(&mut self) -> Option<T> {
        let answer = match self.answer.as_ref()?.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return None,
            answer => answer.ok().flatten(),
        };
        self.answer = None;
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_once() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mut picker = Picker::default();
        assert_eq!(picker.take(), None);
        for chosen in [Some(1), None] {
            let (choose, choice) = tokio::sync::oneshot::channel();
            picker.open(runtime.handle(), async move { choice.await.unwrap() });
            assert_eq!(picker.take(), None);
            assert!(picker.is_open());
            choose.send(chosen).unwrap();
            let mut taken = None;
            while picker.is_open() {
                taken = picker.take();
            }
            assert_eq!(taken, chosen);
        }
    }
}
