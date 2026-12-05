UPDATE maintenance_job SET state='unknown', updated_ms=max(updated_ms,?1) WHERE state='running';
