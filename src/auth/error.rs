//! Failures reported by registration validation and execution.

/// A failure while hashing credentials or persisting the registration.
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
