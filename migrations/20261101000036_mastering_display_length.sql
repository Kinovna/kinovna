-- Údaje HDR mastering displeje bývají delší než 128 znaků (4K HDR soubor se nepřidal).
-- Sloupec už má dvoubajtovou délku, rozšíření je bez kopie tabulky. (Číslo 36: 35 je notifications –
-- dvě migrace se stejným číslem shodily server při startu „previously applied but has been modified“.)
ALTER TABLE media_streams MODIFY mastering_display VARCHAR(1024) NULL;
