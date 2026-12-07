//! Installed extension settings, instruction capture and bounded Wasm JSON calls.
use kanto_contracts::extensions::WasmInvocationResult;
use serde_json::Value;

pub mod bindings;
pub mod settings;

/// Keep compilation and interpretation off the async executor and limit CPU jobs.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    run_blocking(blocking_slot().await?, work).await
}

async fn blocking_slot() -> anyhow::Result<tokio::sync::OwnedSemaphorePermit> {
    static SLOTS: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(4)));
    Ok(SLOTS.clone().acquire_owned().await?)
}

async fn run_blocking<T: Send + 'static>(
    permit: tokio::sync::OwnedSemaphorePermit,
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await?
}

pub mod wasm {
    use super::*;
    use wasmi::{
        Config, Engine, Instance, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder,
    };

    const MAX_JSON_BYTES: usize = 1024 * 1024;

    pub(super) fn engine() -> Engine {
        let mut config = Config::default();
        config.consume_fuel(true);
        config.set_max_recursion_depth(256);
        Engine::new(&config)
    }

    pub(super) fn compile(engine: &Engine, wasm: &[u8]) -> anyhow::Result<Module> {
        anyhow::ensure!(
            wasm.len() <= 2 * 1024 * 1024,
            "extension module exceeds 2 MiB"
        );
        let module = Module::new(engine, wasm)?;
        anyhow::ensure!(
            module.imports().next().is_none(),
            "extension host imports are unsupported"
        );
        Ok(module)
    }

    pub(super) fn instantiate(
        engine: &Engine,
        module: &Module,
    ) -> anyhow::Result<(Store<StoreLimits>, Instance)> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(16 * 1024 * 1024)
            .memories(1)
            .tables(1)
            .table_elements(4096)
            .instances(1)
            .build();
        let mut store = Store::new(engine, limits);
        store.limiter(|limits| limits);
        store.set_fuel(2_000_000)?;
        let linker = <Linker<StoreLimits>>::new(engine);
        let instance = linker.instantiate_and_start(&mut store, module)?;
        Ok((store, instance))
    }

    pub fn invoke_json_bytes(
        wasm: &[u8],
        function: &str,
        input: &Value,
    ) -> anyhow::Result<WasmInvocationResult> {
        let engine = engine();
        let module = compile(&engine, wasm)?;
        let (mut store, instance) = instantiate(&engine, &module)?;
        let memory = exported_memory(&store, &instance)?;
        let alloc = instance.get_typed_func::<i32, i32>(&store, "kanto_alloc")?;
        let free = instance.get_typed_func::<(i32, i32), ()>(&store, "kanto_free")?;
        let call = instance.get_typed_func::<(i32, i32), i64>(&store, function)?;

        let input_bytes = serde_json::to_vec(input)?;
        anyhow::ensure!(
            input_bytes.len() <= MAX_JSON_BYTES,
            "extension input exceeds {MAX_JSON_BYTES} bytes"
        );
        let input_ptr = alloc.call(&mut store, input_bytes.len() as i32)?;
        anyhow::ensure!(
            input_ptr >= 0,
            "extension returned invalid allocation pointer"
        );
        memory.write(&mut store, input_ptr as usize, &input_bytes)?;

        let packed = call.call(&mut store, (input_ptr, input_bytes.len() as i32))?;
        let output_ptr = (packed >> 32) as i32;
        let output_len = (packed & 0xffff_ffff) as i32;
        anyhow::ensure!(
            output_ptr >= 0 && output_len >= 0,
            "extension returned invalid pointer/length"
        );
        anyhow::ensure!(
            output_len as usize <= MAX_JSON_BYTES,
            "extension output exceeds {MAX_JSON_BYTES} bytes"
        );

        let mut output_bytes = vec![0; output_len as usize];
        memory.read(&store, output_ptr as usize, &mut output_bytes)?;
        // JSON-v0 transfers ownership of the output allocation to the host.
        // Echo may return the input allocation itself; copy it before freeing,
        // and never release the same allocation twice.
        if output_ptr != input_ptr {
            free.call(&mut store, (output_ptr, output_len))?;
        }
        free.call(&mut store, (input_ptr, input_bytes.len() as i32))?;
        let output = serde_json::from_slice(&output_bytes)?;
        Ok(WasmInvocationResult { output })
    }

    fn exported_memory(store: &Store<StoreLimits>, instance: &Instance) -> anyhow::Result<Memory> {
        instance
            .get_memory(store, "memory")
            .ok_or_else(|| anyhow::anyhow!("extension must export memory named `memory`"))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use serde_json::json;

        #[tokio::test(flavor = "current_thread")]
        async fn blocking_work_leaves_executor_free() {
            let (started, ready) = tokio::sync::oneshot::channel();
            let (release, wait) = std::sync::mpsc::channel();
            let job = tokio::spawn(super::super::blocking(move || {
                started.send(()).unwrap();
                wait.recv_timeout(std::time::Duration::from_secs(5))?;
                Ok(())
            }));
            ready.await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            release.send(()).unwrap();
            job.await.unwrap().unwrap();
        }

        #[test]
        fn traps_unbounded_start_and_oversized_memory() {
            use wasmi::errors::{ErrorKind, InstantiationError, MemoryError, TableError};

            for (declaration, rejected) in [
                (r#"(memory (export "memory") 300)"#, "memory"),
                ("(table 4097 funcref)", "table"),
                ("(func $start (loop br 0)) (start $start)", "fuel"),
                (r#"(import "host" "example" (func))"#, "import"),
            ] {
                let source = if rejected == "memory" {
                    ECHO_MODULE.replace(r#"(memory (export "memory") 1)"#, declaration)
                } else {
                    ECHO_MODULE.replacen("(module", &format!("(module {declaration}"), 1)
                };
                let bytes = wat::parse_str(source).unwrap();
                let error = invoke_json_bytes(&bytes, "echo", &json!({}))
                    .err()
                    .expect("module declaration must be rejected");
                if rejected == "import" {
                    assert_eq!(error.to_string(), "extension host imports are unsupported");
                    continue;
                }
                let error = error.downcast_ref::<wasmi::Error>().unwrap();
                match rejected {
                    "memory" => assert!(matches!(
                        error.kind(),
                        ErrorKind::Instantiation(InstantiationError::FailedToInstantiateMemory(
                            MemoryError::ResourceLimiterDeniedAllocation
                        ))
                    )),
                    "table" => assert!(matches!(
                        error.kind(),
                        ErrorKind::Instantiation(InstantiationError::FailedToInstantiateTable(
                            TableError::ResourceLimiterDeniedAllocation
                        ))
                    )),
                    "fuel" => assert!(matches!(
                        error.as_trap_code(),
                        Some(wasmi::TrapCode::OutOfFuel)
                    )),
                    _ => unreachable!(),
                }
            }
        }

        const ECHO_MODULE: &str = r#"
                (module
                  (memory (export "memory") 1)
                  (global $heap (mut i32) (i32.const 1024))
                  (func (export "kanto_alloc") (param $len i32) (result i32)
                    (local $ptr i32)
                    global.get $heap
                    local.set $ptr
                    global.get $heap
                    local.get $len
                    i32.add
                    global.set $heap
                    local.get $ptr)
                  (global $freed (mut i32) (i32.const 0))
                  (func (export "kanto_free") (param $ptr i32) (param $len i32)
                    global.get $freed
                    if unreachable end
                    i32.const 1
                    global.set $freed
                    local.get $ptr
                    i32.const 0
                    local.get $len
                    memory.fill)
                  (func (export "echo") (param $ptr i32) (param $len i32) (result i64)
                    local.get $ptr
                    i64.extend_i32_u
                    i64.const 32
                    i64.shl
                    local.get $len
                    i64.extend_i32_u
                    i64.or))
                "#;

        #[test]
        fn invokes_json_wasm_module() {
            let wasm = wat::parse_str(ECHO_MODULE).unwrap();
            let result = invoke_json_bytes(&wasm, "echo", &json!({"ok": true})).unwrap();
            assert_eq!(result.output, json!({"ok": true}));
        }
    }
}
