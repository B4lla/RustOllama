-- Presentation only: never change the project ID, workspace or authority.
CREATE TABLE owner_project_name (
 owner_id TEXT NOT NULL,
 project_id TEXT NOT NULL,
 display_name TEXT NOT NULL CHECK(
  length(CAST(display_name AS BLOB)) BETWEEN 1 AND 256
  AND display_name=trim(display_name)
  AND instr(display_name,char(0))=0
  AND display_name NOT GLOB ('*[' || char(1) || '-' || char(31) || char(127) || '-' || char(159) || ']*')),
 PRIMARY KEY(owner_id,project_id),
 FOREIGN KEY(owner_id,project_id) REFERENCES owner_project(owner_id,project_id)
) STRICT;

CREATE TRIGGER project_name_live_insert BEFORE INSERT ON owner_project_name WHEN NOT EXISTS (
 SELECT 1 FROM owner_project p JOIN owner_workspace w USING(owner_id,workspace_id)
 WHERE p.owner_id=NEW.owner_id AND p.project_id=NEW.project_id AND p.retired=0 AND w.retired=0)
BEGIN SELECT RAISE(ABORT,'project name unavailable'); END;

CREATE TRIGGER project_name_live_update BEFORE UPDATE ON owner_project_name
WHEN NEW.owner_id<>OLD.owner_id OR NEW.project_id<>OLD.project_id OR NOT EXISTS (
 SELECT 1 FROM owner_project p JOIN owner_workspace w USING(owner_id,workspace_id)
 WHERE p.owner_id=OLD.owner_id AND p.project_id=OLD.project_id AND p.retired=0 AND w.retired=0)
BEGIN SELECT RAISE(ABORT,'project name unavailable'); END;

CREATE TRIGGER project_name_no_delete BEFORE DELETE ON owner_project_name
BEGIN SELECT RAISE(ABORT,'project name retained'); END;
