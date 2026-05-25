use crate::bitset::{BitsetCatalog, BitsetMask};
#[cfg(not(feature = "gpu"))]
use crate::combinator::IndexCombination;
#[cfg(not(feature = "gpu"))]
use anyhow::{Result, anyhow};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DeviceCount {
    pub(crate) mask_hits: usize,
    pub(crate) gated_hits: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct GpuCountBatch {
    pub(crate) positions: Vec<u32>,
    pub(crate) counts: Vec<DeviceCount>,
    pub(crate) metrics: GpuBatchMetrics,
}

#[derive(Debug, Clone)]
pub(crate) struct GpuSupportBatch {
    pub(crate) positions: Vec<u32>,
    /// Minimum-sample support after applying any target gate.
    pub(crate) support_hits: Vec<usize>,
    pub(crate) metrics: GpuBatchMetrics,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct GpuBatchMetrics {
    pub(crate) chunks: usize,
    pub(crate) device_combos: usize,
    pub(crate) workgroups: usize,
    pub(crate) invocations: usize,
    pub(crate) words_per_mask: usize,
    pub(crate) upload_bytes: u64,
    pub(crate) output_bytes: u64,
    pub(crate) buffer_reuse_hits: usize,
    pub(crate) buffer_reallocations: usize,
    pub(crate) pack_ms: u64,
    pub(crate) upload_ms: u64,
    pub(crate) gpu_ms: u64,
    pub(crate) readback_ms: u64,
}

#[cfg(feature = "gpu")]
mod gpu {
    use std::sync::mpsc;
    use std::time::Instant;

    use anyhow::{Context, Result, anyhow};
    use bytemuck::{Pod, Zeroable};
    use wgpu::util::DeviceExt;

    use super::{
        BitsetCatalog, BitsetMask, DeviceCount, GpuBatchMetrics, GpuCountBatch, GpuSupportBatch,
    };
    use crate::combinator::IndexCombination;

    const MAX_COMBO_DEPTH: usize = 8;
    const WORKGROUP_SIZE: u32 = 128;
    const PORTABLE_DEFAULT_CHUNK_COMBOS: usize = 1_000_000;
    const APPLE_SILICON_DEFAULT_CHUNK_COMBOS: usize = 8_000_000;
    const GPU_CHUNK_COMBOS_ENV: &str = "BARSMITH_GPU_CHUNK_COMBOS";

    #[repr(C)]
    #[derive(Clone, Copy, Pod, Zeroable)]
    struct Params {
        combo_count: u32,
        words_per_mask: u32,
        last_lo_mask: u32,
        last_hi_mask: u32,
        has_gate: u32,
        _pad0: u32,
        _pad1: u32,
        _pad2: u32,
    }

    pub(crate) struct GpuCountFirstEngine {
        device: wgpu::Device,
        queue: wgpu::Queue,
        pipeline: wgpu::ComputePipeline,
        support_pipeline: wgpu::ComputePipeline,
        bind_group_layout: wgpu::BindGroupLayout,
        masks_buffer: wgpu::Buffer,
        gate_buffer: wgpu::Buffer,
        words_per_mask: usize,
        last_lo_mask: u32,
        last_hi_mask: u32,
        has_gate: bool,
        chunk_combos: usize,
        adapter_name: String,
        backend: String,
        chunk_buffers: Option<ChunkBuffers>,
        chunk_positions: Vec<u32>,
        chunk_combos_scratch: Vec<u32>,
        chunk_lengths: Vec<u32>,
    }

    struct ChunkBuffers {
        combo_capacity: usize,
        output_capacity_bytes: u64,
        bind_group: wgpu::BindGroup,
        combos_buffer: wgpu::Buffer,
        lengths_buffer: wgpu::Buffer,
        params_buffer: wgpu::Buffer,
        output_buffer: wgpu::Buffer,
        readback_buffer: wgpu::Buffer,
    }

    struct InitialChunkData<'a> {
        combos: &'a [u32],
        lengths: &'a [u32],
        params: &'a Params,
    }

    struct ChunkPackingScratch {
        positions: Vec<u32>,
        combos: Vec<u32>,
        lengths: Vec<u32>,
    }

    fn validate_and_count_active(batch: &[IndexCombination], prune_flags: &[u8]) -> Result<usize> {
        if batch.len() != prune_flags.len() {
            return Err(anyhow!(
                "GPU count-first received mismatched batch lengths: batch={}, flags={}",
                batch.len(),
                prune_flags.len()
            ));
        }

        Ok(prune_flags.iter().filter(|&&flag| flag == 0).count())
    }

    fn prepare_chunk_scratch(
        scratch: &mut ChunkPackingScratch,
        active_count: usize,
        chunk_combos: usize,
    ) {
        scratch.positions.clear();
        scratch.combos.clear();
        scratch.lengths.clear();

        let chunk_capacity = active_count.min(chunk_combos).max(1);
        scratch.positions.reserve(chunk_capacity);
        scratch
            .combos
            .reserve(chunk_capacity.saturating_mul(MAX_COMBO_DEPTH));
        scratch.lengths.reserve(chunk_capacity);
    }

    fn pack_next_chunk(
        batch: &[IndexCombination],
        prune_flags: &[u8],
        offset: &mut usize,
        chunk_combos: usize,
        scratch: &mut ChunkPackingScratch,
    ) -> Result<Option<u64>> {
        scratch.positions.clear();
        scratch.combos.clear();
        scratch.lengths.clear();

        let pack_start = Instant::now();
        while *offset < batch.len() && scratch.positions.len() < chunk_combos {
            if prune_flags[*offset] != 0 {
                *offset += 1;
                continue;
            }
            let combo = &batch[*offset];
            if combo.len() > MAX_COMBO_DEPTH {
                return Err(anyhow!(
                    "GPU count-first supports combinations up to depth {MAX_COMBO_DEPTH}; got depth {}",
                    combo.len()
                ));
            }
            scratch.positions.push(*offset as u32);
            scratch.lengths.push(combo.len() as u32);
            for slot in 0..MAX_COMBO_DEPTH {
                let value = combo.get(slot).copied().unwrap_or(0);
                scratch.combos.push(value as u32);
            }
            *offset += 1;
        }

        if scratch.positions.is_empty() {
            Ok(None)
        } else {
            Ok(Some(elapsed_ms(pack_start)))
        }
    }

    impl GpuCountFirstEngine {
        pub(crate) fn new(
            catalog: &BitsetCatalog,
            gate: Option<&BitsetMask>,
            max_len: usize,
        ) -> Result<Self> {
            Self::new_from_word_slices(
                catalog.masks().iter().map(|mask| mask.words.as_slice()),
                gate.map(|mask| mask.words.as_slice()),
                max_len,
            )
        }

        pub(crate) fn new_from_word_slices<'a, M>(
            masks: M,
            gate_words: Option<&[u64]>,
            max_len: usize,
        ) -> Result<Self>
        where
            M: IntoIterator<Item = &'a [u64]>,
        {
            let mask_words = masks.into_iter().collect::<Vec<_>>();
            if mask_words.is_empty() {
                return Err(anyhow!(
                    "GPU count-first requires a non-empty bitset catalog"
                ));
            }
            if max_len == 0 {
                return Err(anyhow!("GPU count-first requires at least one input row"));
            }
            pollster::block_on(Self::new_async(&mask_words, gate_words, max_len))
        }

        pub(crate) fn adapter_name(&self) -> &str {
            &self.adapter_name
        }

        pub(crate) fn backend(&self) -> &str {
            &self.backend
        }

        pub(crate) fn chunk_combos(&self) -> usize {
            self.chunk_combos
        }

        pub(crate) fn workgroup_size(&self) -> u32 {
            WORKGROUP_SIZE
        }

        pub(crate) fn count_batch(
            &mut self,
            batch: &[IndexCombination],
            prune_flags: &[u8],
        ) -> Result<GpuCountBatch> {
            self.with_chunk_scratch(|engine, scratch| {
                engine.count_batch_with_scratch(batch, prune_flags, scratch)
            })
        }

        pub(crate) fn count_support_batch(
            &mut self,
            batch: &[IndexCombination],
            prune_flags: &[u8],
        ) -> Result<GpuSupportBatch> {
            self.with_chunk_scratch(|engine, scratch| {
                engine.count_support_batch_with_scratch(batch, prune_flags, scratch)
            })
        }

        fn with_chunk_scratch<T>(
            &mut self,
            f: impl FnOnce(&mut Self, &mut ChunkPackingScratch) -> Result<T>,
        ) -> Result<T> {
            let mut scratch = ChunkPackingScratch {
                positions: std::mem::take(&mut self.chunk_positions),
                combos: std::mem::take(&mut self.chunk_combos_scratch),
                lengths: std::mem::take(&mut self.chunk_lengths),
            };
            let result = f(self, &mut scratch);
            self.chunk_positions = scratch.positions;
            self.chunk_combos_scratch = scratch.combos;
            self.chunk_lengths = scratch.lengths;
            result
        }

        fn count_batch_with_scratch(
            &mut self,
            batch: &[IndexCombination],
            prune_flags: &[u8],
            scratch: &mut ChunkPackingScratch,
        ) -> Result<GpuCountBatch> {
            let active_count = validate_and_count_active(batch, prune_flags)?;
            let mut all_positions = Vec::with_capacity(active_count);
            let mut all_counts = Vec::with_capacity(active_count);
            let mut metrics = GpuBatchMetrics {
                words_per_mask: self.words_per_mask,
                ..Default::default()
            };
            prepare_chunk_scratch(scratch, active_count, self.chunk_combos);

            let mut offset = 0usize;
            while offset < batch.len() {
                let Some(pack_ms) =
                    pack_next_chunk(batch, prune_flags, &mut offset, self.chunk_combos, scratch)?
                else {
                    continue;
                };

                metrics.pack_ms += pack_ms;
                self.count_chunk(
                    &scratch.combos,
                    &scratch.lengths,
                    scratch.positions.len(),
                    &mut all_counts,
                    &mut metrics,
                )?;
                all_positions.extend_from_slice(&scratch.positions);
                metrics.chunks += 1;
            }

            metrics.device_combos = all_counts.len();
            Ok(GpuCountBatch {
                positions: all_positions,
                counts: all_counts,
                metrics,
            })
        }

        fn count_support_batch_with_scratch(
            &mut self,
            batch: &[IndexCombination],
            prune_flags: &[u8],
            scratch: &mut ChunkPackingScratch,
        ) -> Result<GpuSupportBatch> {
            let active_count = validate_and_count_active(batch, prune_flags)?;
            let mut all_positions = Vec::with_capacity(active_count);
            let mut support_hits = Vec::with_capacity(active_count);
            let mut metrics = GpuBatchMetrics {
                words_per_mask: self.words_per_mask,
                ..Default::default()
            };
            prepare_chunk_scratch(scratch, active_count, self.chunk_combos);

            let mut offset = 0usize;
            while offset < batch.len() {
                let Some(pack_ms) =
                    pack_next_chunk(batch, prune_flags, &mut offset, self.chunk_combos, scratch)?
                else {
                    continue;
                };

                metrics.pack_ms += pack_ms;
                self.count_support_chunk(
                    &scratch.combos,
                    &scratch.lengths,
                    scratch.positions.len(),
                    &mut support_hits,
                    &mut metrics,
                )?;
                all_positions.extend_from_slice(&scratch.positions);
                metrics.chunks += 1;
            }

            metrics.device_combos = support_hits.len();
            Ok(GpuSupportBatch {
                positions: all_positions,
                support_hits,
                metrics,
            })
        }

        async fn new_async(
            mask_words: &[&[u64]],
            gate_words: Option<&[u64]>,
            max_len: usize,
        ) -> Result<Self> {
            let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
                backends: wgpu::Backends::all(),
                ..Default::default()
            });
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                })
                .await
                .context("no compatible GPU adapter found for Barsmith count-first pruning")?;
            let info = adapter.get_info();
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("barsmith-count-first-device"),
                    ..Default::default()
                })
                .await
                .context("failed to create GPU device for Barsmith count-first pruning")?;

            let words_per_mask = max_len.div_ceil(64);
            let mut masks_u32 =
                Vec::with_capacity(mask_words.len() * words_per_mask.saturating_mul(2));
            for words in mask_words {
                for word_index in 0..words_per_mask {
                    let word = words.get(word_index).copied().unwrap_or(0);
                    masks_u32.push(word as u32);
                    masks_u32.push((word >> 32) as u32);
                }
            }
            let gate_u32 = pack_gate(gate_words, words_per_mask);
            let (last_lo_mask, last_hi_mask) = last_word_masks(max_len);

            let masks_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("barsmith-count-first-masks"),
                contents: bytemuck::cast_slice(&masks_u32),
                usage: wgpu::BufferUsages::STORAGE,
            });
            let gate_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("barsmith-count-first-gate"),
                contents: bytemuck::cast_slice(&gate_u32),
                usage: wgpu::BufferUsages::STORAGE,
            });

            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("barsmith-count-first-shader"),
                source: wgpu::ShaderSource::Wgsl(COUNT_FIRST_WGSL.into()),
            });
            let support_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("barsmith-count-first-support-shader"),
                source: wgpu::ShaderSource::Wgsl(COUNT_SUPPORT_WGSL.into()),
            });
            let bind_group_layout =
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("barsmith-count-first-layout"),
                    entries: &[
                        storage_entry(0, true),
                        storage_entry(1, true),
                        storage_entry(2, true),
                        storage_entry(3, true),
                        storage_entry(4, false),
                        wgpu::BindGroupLayoutEntry {
                            binding: 5,
                            visibility: wgpu::ShaderStages::COMPUTE,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: None,
                            },
                            count: None,
                        },
                    ],
                });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("barsmith-count-first-pipeline-layout"),
                bind_group_layouts: &[&bind_group_layout],
                push_constant_ranges: &[],
            });
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("barsmith-count-first-pipeline"),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            });
            let support_pipeline =
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some("barsmith-count-first-support-pipeline"),
                    layout: Some(&pipeline_layout),
                    module: &support_shader,
                    entry_point: Some("main"),
                    compilation_options: Default::default(),
                    cache: None,
                });

            let adapter_name = info.name;
            let backend = format!("{:?}", info.backend);
            let limits = device.limits();
            let max_supported_chunk =
                (limits.max_storage_buffer_binding_size as usize / (MAX_COMBO_DEPTH * 4)).max(1);
            let default_chunk = default_chunk_combos(max_supported_chunk, &adapter_name, &backend);
            let chunk_combos = configured_chunk_combos(default_chunk, max_supported_chunk);
            let chunk_combos = chunk_combos?;

            Ok(Self {
                device,
                queue,
                pipeline,
                support_pipeline,
                bind_group_layout,
                masks_buffer,
                gate_buffer,
                words_per_mask,
                last_lo_mask,
                last_hi_mask,
                has_gate: gate_words.is_some(),
                chunk_combos,
                adapter_name,
                backend,
                chunk_buffers: None,
                chunk_positions: Vec::new(),
                chunk_combos_scratch: Vec::new(),
                chunk_lengths: Vec::new(),
            })
        }

        fn count_chunk(
            &mut self,
            combos: &[u32],
            lengths: &[u32],
            combo_count: usize,
            counts_out: &mut Vec<DeviceCount>,
            metrics: &mut GpuBatchMetrics,
        ) -> Result<()> {
            let params = Params {
                combo_count: combo_count as u32,
                words_per_mask: self.words_per_mask as u32,
                last_lo_mask: self.last_lo_mask,
                last_hi_mask: self.last_hi_mask,
                has_gate: u32::from(self.has_gate),
                _pad0: 0,
                _pad1: 0,
                _pad2: 0,
            };
            let output_size = (combo_count * 2 * std::mem::size_of::<u32>()) as u64;
            let upload_start = Instant::now();
            let buffers_were_reused = self.ensure_chunk_buffers(
                combo_count,
                2,
                Some(InitialChunkData {
                    combos,
                    lengths,
                    params: &params,
                }),
                metrics,
            );
            let buffers = self
                .chunk_buffers
                .as_ref()
                .context("GPU chunk buffers were not initialized")?;

            if buffers_were_reused {
                self.queue
                    .write_buffer(&buffers.combos_buffer, 0, bytemuck::cast_slice(combos));
                self.queue
                    .write_buffer(&buffers.lengths_buffer, 0, bytemuck::cast_slice(lengths));
                self.queue
                    .write_buffer(&buffers.params_buffer, 0, bytemuck::bytes_of(&params));
            }
            metrics.upload_ms += elapsed_ms(upload_start);
            metrics.upload_bytes += (std::mem::size_of_val(combos)
                + std::mem::size_of_val(lengths)
                + std::mem::size_of::<Params>()) as u64;
            metrics.output_bytes += output_size;

            let gpu_start = Instant::now();
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("barsmith-count-first-encoder"),
                });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("barsmith-count-first-pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &buffers.bind_group, &[]);
                let groups = (combo_count as u32).div_ceil(WORKGROUP_SIZE);
                metrics.workgroups += groups as usize;
                metrics.invocations += groups as usize * WORKGROUP_SIZE as usize;
                pass.dispatch_workgroups(groups, 1, 1);
            }
            encoder.copy_buffer_to_buffer(
                &buffers.output_buffer,
                0,
                &buffers.readback_buffer,
                0,
                output_size,
            );
            self.queue.submit(Some(encoder.finish()));
            metrics.gpu_ms += elapsed_ms(gpu_start);

            let readback_start = Instant::now();
            let slice = buffers.readback_buffer.slice(0..output_size);
            let (tx, rx) = mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
            self.device
                .poll(wgpu::PollType::Wait)
                .context("failed while waiting for GPU count-first readback")?;
            rx.recv()
                .context("GPU count-first readback callback did not run")?
                .context("GPU count-first readback mapping failed")?;

            let mapped = slice.get_mapped_range();
            let raw: &[u32] = bytemuck::cast_slice(&mapped);
            counts_out.reserve(combo_count);
            for pair in raw.chunks_exact(2) {
                counts_out.push(DeviceCount {
                    mask_hits: pair[0] as usize,
                    gated_hits: pair[1] as usize,
                });
            }
            drop(mapped);
            buffers.readback_buffer.unmap();
            metrics.readback_ms += elapsed_ms(readback_start);

            Ok(())
        }

        fn count_support_chunk(
            &mut self,
            combos: &[u32],
            lengths: &[u32],
            combo_count: usize,
            support_hits_out: &mut Vec<usize>,
            metrics: &mut GpuBatchMetrics,
        ) -> Result<()> {
            let params = Params {
                combo_count: combo_count as u32,
                words_per_mask: self.words_per_mask as u32,
                last_lo_mask: self.last_lo_mask,
                last_hi_mask: self.last_hi_mask,
                has_gate: u32::from(self.has_gate),
                _pad0: 0,
                _pad1: 0,
                _pad2: 0,
            };
            let output_size = (combo_count * std::mem::size_of::<u32>()) as u64;
            let upload_start = Instant::now();
            let buffers_were_reused = self.ensure_chunk_buffers(
                combo_count,
                1,
                Some(InitialChunkData {
                    combos,
                    lengths,
                    params: &params,
                }),
                metrics,
            );
            let buffers = self
                .chunk_buffers
                .as_ref()
                .context("GPU chunk buffers were not initialized")?;

            if buffers_were_reused {
                self.queue
                    .write_buffer(&buffers.combos_buffer, 0, bytemuck::cast_slice(combos));
                self.queue
                    .write_buffer(&buffers.lengths_buffer, 0, bytemuck::cast_slice(lengths));
                self.queue
                    .write_buffer(&buffers.params_buffer, 0, bytemuck::bytes_of(&params));
            }
            metrics.upload_ms += elapsed_ms(upload_start);
            metrics.upload_bytes += (std::mem::size_of_val(combos)
                + std::mem::size_of_val(lengths)
                + std::mem::size_of::<Params>()) as u64;
            metrics.output_bytes += output_size;

            let gpu_start = Instant::now();
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("barsmith-count-first-support-encoder"),
                });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("barsmith-count-first-support-pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.support_pipeline);
                pass.set_bind_group(0, &buffers.bind_group, &[]);
                let groups = (combo_count as u32).div_ceil(WORKGROUP_SIZE);
                metrics.workgroups += groups as usize;
                metrics.invocations += groups as usize * WORKGROUP_SIZE as usize;
                pass.dispatch_workgroups(groups, 1, 1);
            }
            encoder.copy_buffer_to_buffer(
                &buffers.output_buffer,
                0,
                &buffers.readback_buffer,
                0,
                output_size,
            );
            self.queue.submit(Some(encoder.finish()));
            metrics.gpu_ms += elapsed_ms(gpu_start);

            let readback_start = Instant::now();
            let slice = buffers.readback_buffer.slice(0..output_size);
            let (tx, rx) = mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
            self.device
                .poll(wgpu::PollType::Wait)
                .context("failed while waiting for GPU count-first support readback")?;
            rx.recv()
                .context("GPU count-first support readback callback did not run")?
                .context("GPU count-first support readback mapping failed")?;

            let mapped = slice.get_mapped_range();
            let raw: &[u32] = bytemuck::cast_slice(&mapped);
            support_hits_out.reserve(combo_count);
            support_hits_out.extend(raw.iter().take(combo_count).map(|&count| count as usize));
            drop(mapped);
            buffers.readback_buffer.unmap();
            metrics.readback_ms += elapsed_ms(readback_start);

            Ok(())
        }

        fn ensure_chunk_buffers(
            &mut self,
            combo_count: usize,
            output_words_per_combo: usize,
            initial_data: Option<InitialChunkData<'_>>,
            metrics: &mut GpuBatchMetrics,
        ) -> bool {
            let required_output_bytes =
                (combo_count * output_words_per_combo * std::mem::size_of::<u32>()) as u64;
            let needs_reallocation = self
                .chunk_buffers
                .as_ref()
                .map(|buffers| {
                    buffers.combo_capacity < combo_count
                        || buffers.output_capacity_bytes < required_output_bytes
                })
                .unwrap_or(true);
            if !needs_reallocation {
                metrics.buffer_reuse_hits += 1;
                return true;
            }

            let existing_capacity = self
                .chunk_buffers
                .as_ref()
                .map(|buffers| buffers.combo_capacity)
                .unwrap_or(0);
            let capacity = combo_count.max(existing_capacity).max(1);
            self.chunk_buffers = Some(create_chunk_buffers(
                &self.device,
                &self.bind_group_layout,
                &self.masks_buffer,
                &self.gate_buffer,
                capacity,
                output_words_per_combo,
                initial_data,
            ));
            metrics.buffer_reallocations += 1;
            false
        }
    }

    fn create_chunk_buffers(
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        masks_buffer: &wgpu::Buffer,
        gate_buffer: &wgpu::Buffer,
        capacity: usize,
        output_words_per_combo: usize,
        initial_data: Option<InitialChunkData<'_>>,
    ) -> ChunkBuffers {
        let combos_size = (capacity * MAX_COMBO_DEPTH * std::mem::size_of::<u32>()) as u64;
        let lengths_size = (capacity * std::mem::size_of::<u32>()) as u64;
        let output_size = (capacity * output_words_per_combo * std::mem::size_of::<u32>()) as u64;
        let combos_buffer = match initial_data.as_ref() {
            Some(data) => device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("barsmith-count-first-combos"),
                contents: bytemuck::cast_slice(data.combos),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            }),
            None => device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("barsmith-count-first-combos"),
                size: combos_size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        };
        let lengths_buffer = match initial_data.as_ref() {
            Some(data) => device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("barsmith-count-first-lengths"),
                contents: bytemuck::cast_slice(data.lengths),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            }),
            None => device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("barsmith-count-first-lengths"),
                size: lengths_size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        };
        let params_buffer = match initial_data.as_ref() {
            Some(data) => device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("barsmith-count-first-params"),
                contents: bytemuck::bytes_of(data.params),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            }),
            None => device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("barsmith-count-first-params"),
                size: std::mem::size_of::<Params>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        };
        let output_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("barsmith-count-first-output"),
            size: output_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("barsmith-count-first-readback"),
            size: output_size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("barsmith-count-first-bind-group"),
            layout: bind_group_layout,
            entries: &[
                binding(0, masks_buffer),
                binding(1, &combos_buffer),
                binding(2, &lengths_buffer),
                binding(3, gate_buffer),
                binding(4, &output_buffer),
                binding(5, &params_buffer),
            ],
        });
        ChunkBuffers {
            combo_capacity: capacity,
            output_capacity_bytes: output_size,
            bind_group,
            combos_buffer,
            lengths_buffer,
            params_buffer,
            output_buffer,
            readback_buffer,
        }
    }

    fn default_chunk_combos(max_supported: usize, adapter_name: &str, backend: &str) -> usize {
        let max_supported = max_supported.max(1);
        let preferred = if backend.eq_ignore_ascii_case("metal")
            && adapter_name.to_ascii_lowercase().contains("apple")
        {
            APPLE_SILICON_DEFAULT_CHUNK_COMBOS
        } else {
            PORTABLE_DEFAULT_CHUNK_COMBOS
        };
        preferred.min(max_supported)
    }

    fn configured_chunk_combos(default: usize, max_supported: usize) -> Result<usize> {
        let max_supported = max_supported.max(1);
        let default = default.clamp(1, max_supported);
        let Ok(raw) = std::env::var(GPU_CHUNK_COMBOS_ENV) else {
            return Ok(default);
        };
        let raw = raw.trim();
        if raw.is_empty() {
            return Ok(default);
        }
        let requested = raw.parse::<usize>().with_context(|| {
            format!("{GPU_CHUNK_COMBOS_ENV} must be a positive integer; got {raw:?}")
        })?;
        if requested == 0 {
            return Err(anyhow!("{GPU_CHUNK_COMBOS_ENV} must be greater than zero"));
        }
        Ok(requested.min(max_supported))
    }

    fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
        wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }
    }

    fn binding<'a>(binding: u32, buffer: &'a wgpu::Buffer) -> wgpu::BindGroupEntry<'a> {
        wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
        }
    }

    fn pack_gate(gate_words: Option<&[u64]>, words_per_mask: usize) -> Vec<u32> {
        let mut gate_u32 = Vec::with_capacity(words_per_mask * 2);
        for word_index in 0..words_per_mask {
            let word = gate_words
                .and_then(|words| words.get(word_index).copied())
                .unwrap_or(0);
            gate_u32.push(word as u32);
            gate_u32.push((word >> 32) as u32);
        }
        if gate_u32.is_empty() {
            gate_u32.push(0);
            gate_u32.push(0);
        }
        gate_u32
    }

    fn last_word_masks(max_len: usize) -> (u32, u32) {
        let rem = max_len % 64;
        if rem == 0 {
            return (u32::MAX, u32::MAX);
        }
        if rem <= 32 {
            (((1u64 << rem) - 1) as u32, 0)
        } else {
            (u32::MAX, ((1u64 << (rem - 32)) - 1) as u32)
        }
    }

    fn elapsed_ms(start: Instant) -> u64 {
        (start.elapsed().as_secs_f64() * 1000.0).round() as u64
    }

    const COUNT_FIRST_WGSL: &str = r#"
struct Params {
    combo_count: u32,
    words_per_mask: u32,
    last_lo_mask: u32,
    last_hi_mask: u32,
    has_gate: u32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
}

@group(0) @binding(0) var<storage, read> masks: array<u32>;
@group(0) @binding(1) var<storage, read> combos: array<u32>;
@group(0) @binding(2) var<storage, read> lengths: array<u32>;
@group(0) @binding(3) var<storage, read> gate: array<u32>;
@group(0) @binding(4) var<storage, read_write> output: array<vec2<u32>>;
@group(0) @binding(5) var<uniform> params: Params;

@compute @workgroup_size(128)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let combo_id = id.x;
    if (combo_id >= params.combo_count) {
        return;
    }

    let len = lengths[combo_id];
    var mask_hits = 0u;
    var gated_hits = 0u;

    for (var word_index = 0u; word_index < params.words_per_mask; word_index = word_index + 1u) {
        var lo = 0xffffffffu;
        var hi = 0xffffffffu;

        for (var feature_pos = 0u; feature_pos < len; feature_pos = feature_pos + 1u) {
            let feature_index = combos[combo_id * 8u + feature_pos];
            let base = (feature_index * params.words_per_mask + word_index) * 2u;
            lo = lo & masks[base];
            hi = hi & masks[base + 1u];
        }

        if (word_index + 1u == params.words_per_mask) {
            lo = lo & params.last_lo_mask;
            hi = hi & params.last_hi_mask;
        }

        mask_hits = mask_hits + countOneBits(lo) + countOneBits(hi);

        if (params.has_gate != 0u) {
            let gate_base = word_index * 2u;
            lo = lo & gate[gate_base];
            hi = hi & gate[gate_base + 1u];
        }
        gated_hits = gated_hits + countOneBits(lo) + countOneBits(hi);
    }

    output[combo_id] = vec2<u32>(mask_hits, gated_hits);
}
"#;

    const COUNT_SUPPORT_WGSL: &str = r#"
struct Params {
    combo_count: u32,
    words_per_mask: u32,
    last_lo_mask: u32,
    last_hi_mask: u32,
    has_gate: u32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
}

@group(0) @binding(0) var<storage, read> masks: array<u32>;
@group(0) @binding(1) var<storage, read> combos: array<u32>;
@group(0) @binding(2) var<storage, read> lengths: array<u32>;
@group(0) @binding(3) var<storage, read> gate: array<u32>;
@group(0) @binding(4) var<storage, read_write> output: array<u32>;
@group(0) @binding(5) var<uniform> params: Params;

@compute @workgroup_size(128)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let combo_id = id.x;
    if (combo_id >= params.combo_count) {
        return;
    }

    let len = lengths[combo_id];
    var support_hits = 0u;

    for (var word_index = 0u; word_index < params.words_per_mask; word_index = word_index + 1u) {
        var lo = 0xffffffffu;
        var hi = 0xffffffffu;

        for (var feature_pos = 0u; feature_pos < len; feature_pos = feature_pos + 1u) {
            let feature_index = combos[combo_id * 8u + feature_pos];
            let base = (feature_index * params.words_per_mask + word_index) * 2u;
            lo = lo & masks[base];
            hi = hi & masks[base + 1u];
        }

        if (word_index + 1u == params.words_per_mask) {
            lo = lo & params.last_lo_mask;
            hi = hi & params.last_hi_mask;
        }

        if (params.has_gate != 0u) {
            let gate_base = word_index * 2u;
            lo = lo & gate[gate_base];
            hi = hi & gate[gate_base + 1u];
        }
        support_hits = support_hits + countOneBits(lo) + countOneBits(hi);
    }

    output[combo_id] = support_hits;
}
"#;

    #[cfg(test)]
    mod tests {
        use super::{
            APPLE_SILICON_DEFAULT_CHUNK_COMBOS, PORTABLE_DEFAULT_CHUNK_COMBOS,
            default_chunk_combos, last_word_masks,
        };

        #[test]
        fn last_word_masks_handles_32_bit_boundary() {
            assert_eq!(last_word_masks(160), (u32::MAX, 0));
            assert_eq!(last_word_masks(161), (u32::MAX, 1));
        }

        #[test]
        fn default_chunk_combos_prefers_large_metal_chunks_on_apple_silicon() {
            assert_eq!(
                default_chunk_combos(32_000_000, "Apple M4", "Metal"),
                APPLE_SILICON_DEFAULT_CHUNK_COMBOS
            );
            assert_eq!(
                default_chunk_combos(32_000_000, "Discrete GPU", "Vulkan"),
                PORTABLE_DEFAULT_CHUNK_COMBOS
            );
            assert_eq!(
                default_chunk_combos(2_000_000, "Apple M4", "Metal"),
                2_000_000
            );
        }
    }
}

#[cfg(feature = "gpu")]
pub(crate) use gpu::GpuCountFirstEngine;

#[cfg(not(feature = "gpu"))]
pub(crate) struct GpuCountFirstEngine;

#[cfg(not(feature = "gpu"))]
impl GpuCountFirstEngine {
    pub(crate) fn new(
        _catalog: &BitsetCatalog,
        _gate: Option<&BitsetMask>,
        _max_len: usize,
    ) -> Result<Self> {
        Err(anyhow!(
            "Barsmith was built without the `gpu` feature; rebuild with barsmith-core/gpu"
        ))
    }

    pub(crate) fn new_from_word_slices<'a, M>(
        _masks: M,
        _gate_words: Option<&[u64]>,
        _max_len: usize,
    ) -> Result<Self>
    where
        M: IntoIterator<Item = &'a [u64]>,
    {
        Err(anyhow!(
            "Barsmith was built without the `gpu` feature; rebuild with barsmith-core/gpu"
        ))
    }

    pub(crate) fn adapter_name(&self) -> &str {
        "unavailable"
    }

    pub(crate) fn backend(&self) -> &str {
        "unavailable"
    }

    pub(crate) fn chunk_combos(&self) -> usize {
        0
    }

    pub(crate) fn workgroup_size(&self) -> u32 {
        0
    }

    pub(crate) fn count_batch(
        &mut self,
        _batch: &[IndexCombination],
        _prune_flags: &[u8],
    ) -> Result<GpuCountBatch> {
        Err(anyhow!(
            "Barsmith was built without the `gpu` feature; rebuild with barsmith-core/gpu"
        ))
    }

    pub(crate) fn count_support_batch(
        &mut self,
        _batch: &[IndexCombination],
        _prune_flags: &[u8],
    ) -> Result<GpuSupportBatch> {
        Err(anyhow!(
            "Barsmith was built without the `gpu` feature; rebuild with barsmith-core/gpu"
        ))
    }
}

#[cfg(all(test, feature = "gpu"))]
mod tests {
    use std::collections::HashMap;

    use crate::bitset::{BitsetCatalog, BitsetMask, count_bitsets_precombined_gated};

    use super::GpuCountFirstEngine;

    #[test]
    fn gpu_count_first_matches_cpu_counts_when_adapter_is_available() {
        let masks = vec![
            BitsetMask::from_bools(&(0..130).map(|idx| idx % 2 == 0).collect::<Vec<_>>()),
            BitsetMask::from_bools(&(0..130).map(|idx| idx % 3 != 0).collect::<Vec<_>>()),
            BitsetMask::from_bools(&(0..130).map(|idx| idx % 5 != 1).collect::<Vec<_>>()),
        ];
        let catalog = BitsetCatalog::new(masks, HashMap::new());
        let gate = BitsetMask::from_bools(&(0..130).map(|idx| idx % 7 != 0).collect::<Vec<_>>());
        let mut engine = match GpuCountFirstEngine::new(&catalog, Some(&gate), 130) {
            Ok(engine) => engine,
            Err(error) => {
                eprintln!("skipping GPU parity test because no adapter is available: {error:#}");
                return;
            }
        };

        let batch = vec![
            [0usize, 1].into_iter().collect(),
            [0usize, 2].into_iter().collect(),
            [0usize, 1, 2].into_iter().collect(),
        ];
        let flags = vec![0u8; batch.len()];
        let result = engine
            .count_batch(&batch, &flags)
            .expect("GPU count-first batch should complete");

        assert_eq!(result.counts.len(), batch.len());
        for (combo, gpu) in batch.iter().zip(result.counts.iter()) {
            let selected = combo
                .iter()
                .map(|&idx| &catalog.masks()[idx])
                .collect::<Vec<_>>();
            let cpu = count_bitsets_precombined_gated(&selected, 130, Some(&gate));
            assert_eq!(gpu.mask_hits, cpu.mask_hits);
            assert_eq!(gpu.gated_hits, cpu.gated_hits);
        }

        let support_result = engine
            .count_support_batch(&batch, &flags)
            .expect("GPU support-count batch should complete");

        assert_eq!(support_result.support_hits.len(), batch.len());
        for (combo, support_hits) in batch.iter().zip(support_result.support_hits.iter()) {
            let selected = combo
                .iter()
                .map(|&idx| &catalog.masks()[idx])
                .collect::<Vec<_>>();
            let cpu = count_bitsets_precombined_gated(&selected, 130, Some(&gate));
            assert_eq!(*support_hits, cpu.gated_hits);
        }

        let mut support_first_engine =
            GpuCountFirstEngine::new(&catalog, Some(&gate), 130).expect("GPU engine");
        support_first_engine
            .count_support_batch(&batch, &flags)
            .expect("support-count batch should complete first");
        let exact_after_support = support_first_engine
            .count_batch(&batch, &flags)
            .expect("exact count batch should reallocate output buffers when needed");
        assert_eq!(exact_after_support.counts, result.counts);
    }
}
