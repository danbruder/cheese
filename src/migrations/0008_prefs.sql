-- How a player likes the app set up (JSON, `players::Prefs`), so it follows
-- them to other browsers. NULL until they change something.
ALTER TABLE players ADD COLUMN prefs TEXT;
