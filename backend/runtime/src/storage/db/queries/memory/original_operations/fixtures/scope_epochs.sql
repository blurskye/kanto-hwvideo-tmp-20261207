-- Original71012202 scope tombstones: equal final ownership is not A time.
CREATE TABLE memory_original_scope_epochs(chat_id INTEGER PRIMARY KEY,epoch INTEGER NOT NULL CHECK(epoch>0 AND typeof(epoch)='integer'));
INSERT INTO memory_original_scope_epochs(chat_id,epoch) SELECT id,1 FROM chats;
CREATE TRIGGER memory_original_chat_insert AFTER INSERT ON chats BEGIN
 INSERT INTO memory_original_scope_epochs(chat_id,epoch) VALUES(NEW.id,1) ON CONFLICT(chat_id) DO UPDATE SET epoch=epoch+1;
END;
CREATE TRIGGER memory_original_chat_update AFTER UPDATE OF project_id,bot_id ON chats
WHEN NEW.project_id IS NOT OLD.project_id OR NEW.bot_id IS NOT OLD.bot_id BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id=OLD.id;
END;
CREATE TRIGGER memory_original_chat_delete AFTER DELETE ON chats BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id=OLD.id;
END;
CREATE TRIGGER memory_original_project_grant_insert AFTER INSERT ON project_owners BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE project_id=NEW.project_id);
END;
CREATE TRIGGER memory_original_project_grant_update AFTER UPDATE ON project_owners BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE project_id IN(OLD.project_id,NEW.project_id));
END;
CREATE TRIGGER memory_original_project_grant_delete AFTER DELETE ON project_owners BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE project_id=OLD.project_id);
END;
CREATE TRIGGER memory_original_project_delete AFTER DELETE ON projects BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE project_id=OLD.id);
END;
CREATE TRIGGER memory_original_bot_update AFTER UPDATE OF principal_id ON bots
WHEN NEW.principal_id IS NOT OLD.principal_id BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE bot_id=OLD.id);
END;
CREATE TRIGGER memory_original_bot_delete AFTER DELETE ON bots BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE bot_id=OLD.id);
END;
CREATE TRIGGER memory_original_task_insert AFTER INSERT ON task_executions BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT chat_id FROM agent_runs WHERE coalesce(root_run_id,id)=NEW.run_id);
END;
CREATE TRIGGER memory_original_task_update AFTER UPDATE OF principal_id,run_id ON task_executions
WHEN NEW.principal_id IS NOT OLD.principal_id OR NEW.run_id IS NOT OLD.run_id BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT chat_id FROM agent_runs WHERE coalesce(root_run_id,id) IN(OLD.run_id,NEW.run_id));
END;
CREATE TRIGGER memory_original_task_delete AFTER DELETE ON task_executions BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT chat_id FROM agent_runs WHERE coalesce(root_run_id,id)=OLD.run_id);
END;
CREATE TRIGGER memory_original_run_insert AFTER INSERT ON agent_runs BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id=NEW.chat_id;
END;
CREATE TRIGGER memory_original_run_update AFTER UPDATE OF chat_id,root_run_id ON agent_runs
WHEN NEW.chat_id IS NOT OLD.chat_id OR NEW.root_run_id IS NOT OLD.root_run_id BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(OLD.chat_id,NEW.chat_id);
END;
CREATE TRIGGER memory_original_run_delete AFTER DELETE ON agent_runs BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id=OLD.chat_id;
END;
