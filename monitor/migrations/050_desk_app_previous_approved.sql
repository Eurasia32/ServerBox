-- The last approved version replaced by a pending unapproved package, kept
-- independently of rollback eligibility (`desk_app_previous`) so approving a
-- replacement after a withdrawal or trust upgrade still emits `plugin-updated`.
ALTER TABLE desk_app_package ADD COLUMN previous_approved_version TEXT;
