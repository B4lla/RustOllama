UPDATE run SET last_seq=last_seq+1,state='interrupted'
WHERE state NOT IN ('completed','failed','cancelled','interrupted');
