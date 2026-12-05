-- A first cursor starts at 1; an existing cursor advances by one only.
-- Rust additionally verifies the acknowledged event/version in the transaction.
INSERT INTO event_cursor(owner_id,run_id,client_id,last_seq)
SELECT ?1,?2,?3,?4
WHERE ?4=1 OR EXISTS (
    SELECT 1 FROM event_cursor
    WHERE owner_id=?1 AND run_id=?2 AND client_id=?3 AND last_seq=?4-1
)
ON CONFLICT(owner_id,run_id,client_id) DO UPDATE SET last_seq=excluded.last_seq
WHERE event_cursor.last_seq=excluded.last_seq-1;
