///
pub fn is_unique_violation_of(err: &sqlx::Error, constraint: &str) -> bool {
    matches!(
    err,
    sqlx::Error::Database(db_err)
        if db_err.is_unique_violation() && db_err.constraint() == Some(constraint)
    )
}

///
pub fn is_unique_constraint_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db_err) if db_err.is_unique_violation())
}
