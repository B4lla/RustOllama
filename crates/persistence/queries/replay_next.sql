SELECT coalesce(c.last_seq,0),r.last_seq,e.seq,e.timestamp_ms,e.state,e.version_major,e.version_minor
FROM local_owner l
JOIN replay_grant g ON g.owner_id=l.owner_id AND g.revoked=0
JOIN run r ON r.owner_id=g.owner_id AND r.run_id=g.run_id
LEFT JOIN event_cursor c ON c.owner_id=g.owner_id AND c.run_id=g.run_id AND c.client_id=g.client_id
LEFT JOIN run_event e ON e.owner_id=g.owner_id AND e.run_id=g.run_id AND e.seq=coalesce(c.last_seq,0)+1
WHERE l.singleton=1 AND l.linux_uid=? AND g.run_id=? AND g.client_id=?;
