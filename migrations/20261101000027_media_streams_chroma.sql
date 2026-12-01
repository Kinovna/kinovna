-- MediaInfo vrací u některých souborů delší podvzorkování barev („4:2:0 (Type 2)“): analýza je
-- zkracuje, sloupec má rezervu (rozšíření VARCHAR je v MariaDB bez přestavby tabulky).
ALTER TABLE media_streams MODIFY chroma VARCHAR(32);
