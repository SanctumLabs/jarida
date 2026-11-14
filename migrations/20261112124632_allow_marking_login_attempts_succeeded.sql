-- A login attempt is recorded as a failure before its password is checked, so attempts still
-- being checked count toward the login limit, and is marked succeeded afterwards. The runtime
-- role may change only that column.
GRANT UPDATE (succeeded) ON login_attempts TO jarida_app;
