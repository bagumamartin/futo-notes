use crate::contract::FileChange;

pub(crate) struct Committed<T> {
    pub(crate) result: T,
    pub(crate) changes: Vec<FileChange>,
}

impl<T> Committed<T> {
    pub(crate) fn new(result: T, changes: Vec<FileChange>) -> Self {
        Self { result, changes }
    }

    pub(crate) fn unchanged(result: T) -> Self {
        Self::new(result, Vec::new())
    }
}

#[derive(Debug)]
pub(crate) struct CommitFailure {
    pub(crate) message: String,
    pub(crate) changes: Vec<FileChange>,
}

impl CommitFailure {
    pub(crate) fn new(message: String, changes: Vec<FileChange>) -> Self {
        Self { message, changes }
    }

    pub(crate) fn before_commit(message: String) -> Self {
        Self::new(message, Vec::new())
    }
}

impl From<String> for CommitFailure {
    fn from(message: String) -> Self {
        Self::before_commit(message)
    }
}

pub(crate) type CommitResult<T> = Result<Committed<T>, CommitFailure>;
