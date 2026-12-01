-- Sdílení se všemi uživateli i k úpravám položek (`shared_edit`).
ALTER TABLE lists
  MODIFY visibility ENUM('private','shared','shared_edit') NOT NULL DEFAULT 'private';
