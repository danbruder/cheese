-- Claimed names are unique: `name_key` is the name in lowercase, and having
-- one is what makes a player an account (name + password, no email).
-- Accounts from before keep their email, which still signs them in;
-- `players::give_names` gives them their key.
ALTER TABLE players ADD COLUMN name_key TEXT;
CREATE UNIQUE INDEX players_name_key ON players(name_key) WHERE name_key IS NOT NULL;

-- Names are one word now.
UPDATE players SET name = replace(name, ' ', '') WHERE bot IS NULL;
