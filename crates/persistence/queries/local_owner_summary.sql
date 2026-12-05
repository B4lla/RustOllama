SELECT count(r.run_id), count(CASE WHEN r.state='interrupted' THEN 1 END)
FROM local_owner b LEFT JOIN run r ON r.owner_id=b.owner_id
WHERE b.singleton=1 AND b.linux_uid=?
GROUP BY b.singleton;
