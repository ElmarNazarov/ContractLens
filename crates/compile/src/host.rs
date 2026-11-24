//! Sandboxed execution of WASM artifacts with wasmi (CL-SEC: no imports, fuel and memory caps).
use serde_json::Value as J;
use wasmi::{
    Config, Engine, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc,
};

pub struct Limits {
    pub fuel: u64,
    pub memory_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            fuel: 2_000_000_000,
            memory_bytes: 64 * 1024 * 1024,
        }
    }
}

pub struct Artifact {
    store: Store<StoreLimits>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    free: TypedFunc<(u32, u32), ()>,
    forward: TypedFunc<(u32, u32), u64>,
    backward: TypedFunc<(u32, u32), u64>,
    info: TypedFunc<(), u64>,
    fuel: u64,
    memory_bytes: usize,
}

fn e(x: impl std::fmt::Display) -> String {
    x.to_string()
}

impl Artifact {
    pub fn load(wasm: &[u8], limits: &Limits) -> Result<Artifact, String> {
        let mut cfg = Config::default();
        cfg.consume_fuel(true);
        let engine = Engine::new(&cfg);
        let module = Module::new(&engine, wasm).map_err(e)?;
        if module.imports().len() != 0 {
            return Err(
                "artifact imports host functions; only import-free modules are executed".into(),
            );
        }
        let lim = StoreLimitsBuilder::new()
            .memory_size(limits.memory_bytes)
            .instances(1)
            .memories(1)
            .tables(1)
            .build();
        let mut store = Store::new(&engine, lim);
        store.limiter(|l| l);
        store.set_fuel(limits.fuel).map_err(e)?;
        let linker = <Linker<StoreLimits>>::new(&engine);
        let inst = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(e)?;
        let memory = inst
            .get_memory(&store, "memory")
            .ok_or("artifact exports no memory")?;
        Ok(Artifact {
            alloc: inst.get_typed_func(&store, "cl_alloc").map_err(e)?,
            free: inst.get_typed_func(&store, "cl_free").map_err(e)?,
            forward: inst.get_typed_func(&store, "cl_forward").map_err(e)?,
            backward: inst.get_typed_func(&store, "cl_backward").map_err(e)?,
            info: inst.get_typed_func(&store, "cl_info").map_err(e)?,
            store,
            memory,
            fuel: limits.fuel,
            memory_bytes: limits.memory_bytes,
        })
    }

    fn call(&mut self, f: TypedFunc<(u32, u32), u64>, input: &J) -> Result<J, String> {
        self.store.set_fuel(self.fuel).map_err(e)?;
        let bytes = serde_json::to_vec(input).map_err(e)?;
        let ptr = self
            .alloc
            .call(&mut self.store, bytes.len() as u32)
            .map_err(|x| format!("trap: {x}"))?;
        self.memory
            .write(&mut self.store, ptr as usize, &bytes)
            .map_err(e)?;
        let packed = f
            .call(&mut self.store, (ptr, bytes.len() as u32))
            .map_err(|x| format!("trap: {x}"))?;
        self.free
            .call(&mut self.store, (ptr, bytes.len() as u32))
            .map_err(|x| format!("trap: {x}"))?;
        self.take(packed)
    }

    fn take(&mut self, packed: u64) -> Result<J, String> {
        let (p, n) = ((packed >> 32) as u32, (packed & 0xffff_ffff) as u32);
        // The packed pointer and length come from the guest: bound them by the memory limit
        // and the guest's actual memory before allocating a host buffer of that size.
        let size = self.memory.data(&self.store).len();
        if n as usize > self.memory_bytes
            || (p as usize)
                .checked_add(n as usize)
                .is_none_or(|end| end > size)
        {
            return Err(format!(
                "artifact result ({n} bytes at {p}) lies outside its memory or exceeds the memory limit"
            ));
        }
        let mut buf = vec![0u8; n as usize];
        self.memory
            .read(&self.store, p as usize, &mut buf)
            .map_err(e)?;
        self.free.call(&mut self.store, (p, n)).map_err(e)?;
        serde_json::from_slice(&buf).map_err(e)
    }

    /// `{"ok": ...}` or `{"error": {...}}` envelope.
    pub fn forward(&mut self, input: &J) -> Result<J, String> {
        let f = self.forward;
        self.call(f, input)
    }

    pub fn backward(&mut self, target: &J, complement: Option<&J>) -> Result<J, String> {
        let f = self.backward;
        self.call(
            f,
            &serde_json::json!({"target": target, "complement": complement}),
        )
    }

    pub fn info(&mut self) -> Result<J, String> {
        self.store.set_fuel(self.fuel).map_err(e)?;
        let packed = self.info.call(&mut self.store, ()).map_err(e)?;
        self.take(packed)
    }
}
