-- The approved version of a desk app its last update replaced, kept to go back
-- to: one an app, with the files it was made of (`core::blobs`).
CREATE TABLE desk_app_previous (
    app_id TEXT PRIMARY KEY REFERENCES desk_app_package(app_id) ON DELETE CASCADE,
    version TEXT NOT NULL,
    manifest TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    approved_permissions TEXT NOT NULL,
    installed_at TEXT NOT NULL,
    approved_at TEXT,
    signed_by TEXT
);

CREATE TABLE desk_app_previous_file (
    app_id TEXT NOT NULL REFERENCES desk_app_previous(app_id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    size INTEGER NOT NULL,
    PRIMARY KEY (app_id, path)
);

-- The version the owner went back from: the agent does not install it again on
-- its own.
ALTER TABLE desk_app_package ADD COLUMN rolled_back_from TEXT;
