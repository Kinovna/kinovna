-- Automatická aktualizace pluginu z katalogu (úloha „Aktualizovat pluginy“).
ALTER TABLE plugins ADD COLUMN auto_update BOOLEAN NOT NULL DEFAULT TRUE;
