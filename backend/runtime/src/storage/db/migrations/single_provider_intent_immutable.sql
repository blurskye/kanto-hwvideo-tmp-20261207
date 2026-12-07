create trigger if not exists single_provider_intent_immutable
before update of principal_id,operation_id,intent_hash,provider_id,account_id,model_id,model_revision,account_revision,subject_key,subject_revision,request_json,input_ceiling,output_ceiling,deadline,created_at on accepted_single_provider_operations
begin select raise(abort, 'Accepted provider intent is immutable'); end;
