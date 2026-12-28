//! Failures reported by authentication and registration use cases.

/// A failure while hashing credentials or persisting the registration.
#[derive(Debug)]
pub(crate) enum RegistrationError {
    /// The normalized email is already registered.
    EmailConflict,
    /// The database operation failed or exhausted its retry budget.
    Unavailable,
    /// The database did not confirm the outcome of the commit.
    OutcomeUnknown,
    /// All password hashing slots are occupied.
    HashCapacity,
    /// Password hashing or its blocking task failed.
    HashFailed,
}

/// The registration field that failed validation.
pub(super) enum InvalidRegistration {
    /// The email violates the supported address syntax or length.
    Email,
    /// The password length falls outside the accepted range.
    Password,
}

/// A failure while verifying credentials, loading identity, or changing a password.
#[derive(Debug)]
pub(crate) enum AuthError {
    /// The credentials or authenticated account version are invalid.
    Unauthenticated,
    /// The supplied current password did not match.
    WrongPassword,
    /// The new password violates the password policy.
    InvalidPassword,
    /// A concurrent account change invalidated the password update.
    VersionConflict,
    /// An account query or write could not run successfully.
    Unavailable,
    /// The database did not confirm the password update commit.
    OutcomeUnknown,
    /// All password verification and hashing slots are occupied.
    HashCapacity,
    /// Password processing failed, including when a stored hash is malformed.
    HashFailed,
}

/// A failure in the shared password worker.
#[derive(Debug)]
pub(super) enum PasswordError {
    /// No worker permit is available.
    Capacity,
    /// Hashing, verification, or the blocking task failed.
    Failed,
}

/// Maps password worker failures into registration outcomes.
impl From<PasswordError> for RegistrationError {
    /// Preserve the distinction between capacity and execution failures.
    fn from(error: PasswordError) -> Self {
        match error {
            PasswordError::Capacity => Self::HashCapacity,
            PasswordError::Failed => Self::HashFailed,
        }
    }
}

/// Maps password worker failures into authentication outcomes.
impl From<PasswordError> for AuthError {
    /// Preserve the distinction between capacity and execution failures.
    fn from(error: PasswordError) -> Self {
        match error {
            PasswordError::Capacity => Self::HashCapacity,
            PasswordError::Failed => Self::HashFailed,
        }
    }
}
