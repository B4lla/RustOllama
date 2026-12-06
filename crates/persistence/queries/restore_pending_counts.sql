SELECT (SELECT count(*) FROM replay_grant WHERE revoked=0),
       (SELECT count(*) FROM maintenance_job WHERE state IN ('queued','running')),
       (SELECT count(*) FROM run WHERE state NOT IN ('completed','failed','cancelled','interrupted')),
       (SELECT autostart_requested FROM product_preference WHERE singleton=1);
