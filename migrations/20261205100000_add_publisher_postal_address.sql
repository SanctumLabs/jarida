-- A Publisher's Postal Address, printed in the footer of every Issue Email they Send (CAN-SPAM).
-- Required to request review and to Send; existing Profiles have none until the Publisher adds
-- it. Adding a nullable column changes no rows. See docs/superpowers/specs/2026-12-05-issues-design.md.
ALTER TABLE publisher_profiles ADD COLUMN postal_address text NULL;
