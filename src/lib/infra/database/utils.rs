/// Returns `true` if the given [`sqlx::Error`] is a database unique-constraint
/// violation for the specified constraint name.
///
/// This is useful when handling insert or update failures where a specific
/// unique index or constraint should be detected and handled separately.
///
/// # Parameters
///
/// - `err`: The SQLx error to inspect.
/// - `constraint`: The expected database constraint name.
///
/// # Returns
///
/// `true` if `err` is a database error, represents a unique-constraint
/// violation, and its constraint name matches `constraint`; otherwise `false`.
pub fn is_unique_violation_of(err: &sqlx::Error, constraint: &str) -> bool {
    matches!(
    err,
    sqlx::Error::Database(db_err)
        if db_err.is_unique_violation() && db_err.constraint() == Some(constraint)
    )
}

/// Returns `true` if the provided SQLx error represents a database unique constraint violation.
///
/// This checks whether the error is a `sqlx::Error::Database` variant and whether the
/// underlying database error reports a unique constraint violation. All other error
/// variants return `false`.
pub fn is_unique_constraint_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db_err) if db_err.is_unique_violation())
}
