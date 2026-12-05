-- Only active runs are inspected at startup; full history checks are offline.
SELECT EXISTS (
    SELECT 1 FROM run r
    WHERE r.state IN ('preparing','model','tool_request','approval','running_tool')
      AND (r.last_seq=9223372036854775807 OR r.last_seq<2
           OR NOT EXISTS (SELECT 1 FROM run_event e
               WHERE e.owner_id=r.owner_id AND e.run_id=r.run_id AND e.seq=r.last_seq
                 AND e.state=r.state AND e.timestamp_ms=r.last_ms
                 AND e.version_major=1 AND e.version_minor=0)
           OR EXISTS (SELECT 1 FROM run_event e
               WHERE e.owner_id=r.owner_id AND e.run_id=r.run_id AND e.seq>r.last_seq))
);
