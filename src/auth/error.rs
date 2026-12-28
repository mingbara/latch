pub(crate) enum RegistrationError {
    EmailConflict,
    Unavailable,
    OutcomeUnknown,
    HashCapacity,
    HashFailed,
}

pub(super) enum InvalidRegistration {
    Email,
    Password,
}
