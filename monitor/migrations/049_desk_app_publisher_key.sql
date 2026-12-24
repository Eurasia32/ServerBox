-- Fingerprint of the publisher's own key, when it signed the package
-- (`sbm_app_runtime::sign::Signer::Publisher`): what its other packages, and the
-- next versions, are held to.
ALTER TABLE desk_app_package ADD COLUMN publisher_key TEXT;
ALTER TABLE desk_app_previous ADD COLUMN publisher_key TEXT;
