CREATE VIRTUAL TABLE search_index USING fts5(name,url,host,package,hash,state, tokenize='unicode61 remove_diacritics 2');
INSERT INTO search_index(rowid,name,url,host,package,hash,state)
 SELECT l.id,l.name,l.url,l.host,p.name,l.hash_hex,l.state FROM links l JOIN packages p ON p.id=l.package_id;
INSERT INTO search_index(rowid,name,url,host,hash,state)
 SELECT -id,name,url,host,hash_hex,'finished' FROM history;
CREATE TRIGGER link_index AFTER INSERT ON links BEGIN
 INSERT INTO search_index(rowid,name,url,host,package,hash,state)
 VALUES(new.id,new.name,new.url,new.host,(SELECT name FROM packages WHERE id=new.package_id),new.hash_hex,new.state);
END;
CREATE TRIGGER link_refresh AFTER UPDATE OF name,url,host,package_id,hash_hex,state ON links BEGIN
 UPDATE search_index SET name=new.name,url=new.url,host=new.host,package=(SELECT name FROM packages WHERE id=new.package_id),hash=new.hash_hex,state=new.state WHERE rowid=new.id;
END;
CREATE TRIGGER link_cleanup AFTER DELETE ON links BEGIN
 DELETE FROM search_index WHERE rowid=old.id;
END;
CREATE TRIGGER history_index AFTER INSERT ON history BEGIN
 INSERT INTO search_index(rowid,name,url,host,hash,state) VALUES(-new.id,new.name,new.url,new.host,new.hash_hex,'finished');
END;
CREATE TRIGGER history_cleanup AFTER DELETE ON history BEGIN
 DELETE FROM search_index WHERE rowid=-old.id;
END;
