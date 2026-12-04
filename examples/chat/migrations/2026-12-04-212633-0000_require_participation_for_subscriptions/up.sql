ALTER TABLE subscriptions
ADD CONSTRAINT claims_require_participation
CHECK ((subscriptions.claims & 6) = 6);
