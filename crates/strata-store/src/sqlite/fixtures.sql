-- Synthetic local inventory with one tombstone and one completed task.
INSERT INTO thin_pool(pool_id,vg_name,lv_name,size_bytes,used_bytes,meta_used_pct,warn_pct,block_pct,sampled_at)
VALUES ('00000000-0000-0000-0000-000000000001','vg','pool',1024,0,0,70,85,0);
INSERT INTO volume_lv(volume_id,pool_id,lv_name,size_bytes,created_at)
SELECT pool_id,pool_id,'vol',256,0 FROM thin_pool;
INSERT INTO spec_vpc SELECT pool_id,1,'{}',1,1,0 FROM thin_pool;
INSERT INTO spec_workload
SELECT pool_id,'vm','{"resources":{"millivcpu":1000,"max_millivcpu":1000}}','running',1,1,'stratactl',NULL,0 FROM thin_pool;
INSERT INTO spec_workload
SELECT '00000000-0000-0000-0000-000000000002',kind,spec,'stopped',2,2,order_source,1,1 FROM spec_workload;
INSERT INTO runtime_unit(workload_id,unit_name,cgroup_path)
SELECT workload_id,'test.service','/strata.slice/test' FROM spec_workload WHERE deleted_at IS NULL;
INSERT INTO order_log(seq,received_at,source,resource_type,resource_id,action,payload_sha256)
SELECT order_seq,0,'stratactl','task',workload_id,'run_task',printf('%064x',order_seq) FROM spec_workload;
INSERT INTO order_receipt
SELECT seq,source,resource_id,'run_task',zeroblob(8),payload_sha256,1,X'00',1000 FROM order_log;
UPDATE node_status_cursor SET last_seq = 1;
INSERT INTO local_task(id,kind,state,order_seq,record_version,input,finished_at,result,status_seq)
SELECT workload_id,'backup',CASE WHEN deleted_at IS NULL THEN 'running' ELSE 'succeeded' END,
       order_seq,1,'{}',deleted_at,CASE WHEN deleted_at IS NOT NULL THEN '{}' END,deleted_at
FROM spec_workload;
