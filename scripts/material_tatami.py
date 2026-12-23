"""Prepare a five-map Tatami job for our own square, opaque base colours.

The normal path only emits ComfyUI API JSON and a byte-for-byte input copy.
--run is for a dedicated offline ComfyUI checkout with local weights. It
runs entirely in this CLI process, without a listener or a user queue.
No model download, UI registration or game asset installation is performed.
"""
import argparse
import asyncio
from hashlib import file_digest
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

from PIL import Image


LOCK = Path(__file__).with_suffix(".json")
CHANNELS = {
    # Output name, conditioning, VAE, postprocess
    "basecolor": ("albedo", "albedo", "albedo"),
    "roughness": ("albedo", "albedo", None),
    "height": ("depth", "depth_log_stage2", "depth"),
    "ao": ("depth", "depth_log_stage2", None),
    "normal": ("normals", "normals", "normals"),
}
SIDES = (512, 1024, 2048)


def digest(path):
    with path.open("rb") as f:
        return file_digest(f, "sha256").hexdigest()


def manifest():
    return json.loads(LOCK.read_text(encoding="utf-8"))


def dump(path, document):
    path.write_bytes((json.dumps(document, sort_keys=True, indent=2)+"\n").encode())


def graph(image, source_side, side):
    """Match the pinned image-to-material template, sharing the three encodes."""
    if image not in ("source.png", "source.jpg") or side not in SIDES:
        raise ValueError("Unexpected input name or resolution")
    nodes = {}

    def add(kind, **inputs):
        number = str(len(nodes) + 1)
        nodes[number] = {"class_type": kind, "inputs": inputs}
        return [number, 0]

    pixels = add("LoadImage", image=image)
    if source_side != side:
        pixels = add("ImageScale", image=pixels, upscale_method="lanczos",
                     width=side, height=side, crop="disabled")
    unet = add("UNETLoader", unet_name="qwen_image_edit_2509_int8_convrot.safetensors",
               weight_dtype="default")
    base = add("SeamlessTiling", model=unet, tile_x=True, tile_y=True)
    model = add("ModelSamplingAuraFlow", model=base, shift=1.73, sampling="img_to_img_velocity")
    noise = add("DisableNoise")
    sampler = add("KSamplerSelect", sampler_name="euler")
    sigmas = add("ManualSigmas", sigmas="0.5, 0")

    inputs = {}
    for channel, (cond, codec, post) in CHANNELS.items():
        if codec not in inputs:
            conditioning = add("ConditioningLoader",
                               conditioning_name=f"marigold_v2_{cond}_conditioning.safetensors")
            decoder = add("VAELoader", vae_name=f"marigold_v2_{codec}_vae.safetensors")
            vae = add("SeamlessTilingVAE", vae=decoder, tile_x=True, tile_y=True)
            encoded = add("VAEEncode", pixels=pixels, vae=vae)
            inputs[codec] = (conditioning, vae, encoded)
        conditioning, vae, encoded = inputs[codec]
        variant = add("LoraLoaderModelOnly", model=model, strength_model=1.,
                      lora_name=f"comfy_tatami_{channel}.safetensors")
        guider = add("BasicGuider", model=variant, conditioning=conditioning)
        out = add("SamplerCustomAdvanced", noise=noise, guider=guider, sampler=sampler,
                  sigmas=sigmas, latent_image=encoded)
        decoded = add("VAEDecode", samples=out, vae=vae)
        if post:
            decoded = add("MarigoldV2PostProcess", image=decoded, prediction=post)
        scalar = channel not in ("basecolor", "normal")
        add("SaveImageAdvanced", images=decoded, filename_prefix="tatami_"+channel,
            **{"format": "png", "format.bit_depth": "16-bit" if channel == "height" else "8-bit",
               "format.input_color_space": "sRGB",
               "format.channels": "grayscale (1 channel)" if scalar else "auto"})
    return nodes


def validate_models(models, files):
    root = models.resolve(strict=True)
    for name, info in files.items():
        target = (root/name).resolve(strict=True)
        if (not target.is_relative_to(root) or target.stat().st_size != info["size"]
                or digest(target) != info["sha256"]):
            raise ValueError(f"{name} does not match the recorded model revision")


def prepare(src, dest, side):
    if dest.exists() and (not dest.is_dir() or any(dest.iterdir())):
        raise FileExistsError(f"Choose an empty directory for this job: {dest}")
    with Image.open(src) as im:
        if (im.format not in ("PNG", "JPEG") or im.mode != "RGB" or im.width != im.height
                or not 64 <= im.width <= 8192 or getattr(im, "n_frames", 1) != 1
                or im.getexif().get(274, 1) != 1 or "transparency" in im.info):
            raise ValueError("Use a single opaque, upright square RGB PNG or JPEG")
        width = im.width
        name = "source.png" if im.format == "PNG" else "source.jpg"
        im.load()
    prompt = graph(name, width, side)
    source = dest/"input"/name
    source.parent.mkdir(parents=True)
    shutil.copyfile(src, source)
    if digest(source) != digest(src):
        raise ValueError("Input changed during staging")
    plan = dest/"api.json"
    dump(plan, prompt)
    job = dict(source=src.name, input_sha256=digest(source), source_side=width, side=side,
               graph_sha256=digest(plan), template=manifest()["template"],
               lock_sha256=digest(LOCK), model=manifest()["model"])
    dump(dest/"job.json", job)
    return job, prompt

def runtime(checkout, models, dest, reserve):
    """Initialise the pinned, optional Comfy backend in a disposable process."""
    rev = subprocess.check_output(["git", "-C", str(checkout), "rev-parse", "HEAD"], text=True).strip()
    if rev != manifest()["comfy_commit"]:
        raise ValueError(f"Unverified ComfyUI internals at {rev}. Use the recorded version or export API JSON.")
    if (checkout/"extra_model_paths.yaml").exists():
        raise ValueError("This runner expects a separate checkout with no external model paths")
    if not 0 <= reserve <= 96:
        raise ValueError("Invalid memory reserve in GiB")
    scratch = dest/"work"
    for folder in (scratch/"user", scratch/"temp", dest/"maps"):
        folder.mkdir(parents=True, exist_ok=True)
    os.environ.update(HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1",
                      OMP_NUM_THREADS="2", OPENBLAS_NUM_THREADS="1")
    sys.path.insert(0, str(checkout))
    sys.argv = [
        str(checkout/"main.py"), "--offline", "--disable-all-custom-nodes", "--disable-auto-launch",
        "--disable-assets", "--disable-metadata", "--disable-dynamic-vram", "--novram",
        "--disable-smart-memory", "--disable-pinned-memory", "--disable-cuda-malloc",
        "--reserve-vram", str(reserve), "--base-directory", str(scratch),
        "--input-directory", str(dest/"input"), "--output-directory", str(dest/"maps"),
        "--user-directory", str(scratch/"user"), "--temp-directory", str(scratch/"temp"),
        "--models-directory", str(models),
    ]
    import main as backend
    if Path(backend.__file__).resolve() != checkout/"main.py":
        raise RuntimeError("Could not load the requested backend")
    backend.folder_paths.set_temp_directory(str(scratch/"temp"))
    return backend


def gpu_budget(free, total, reserve_gib, limit_gib):
    """Restrict the Torch allocator separately from Comfy's offload policy."""
    if not (0 <= reserve_gib <= 96 and 0 < limit_gib <= 192 and 0 < free <= total):
        raise ValueError("Invalid GPU memory budget")
    cap = min(int(limit_gib * 2**30), free - int(reserve_gib * 2**30))
    if cap < 2**30:
        raise MemoryError("Not enough free GPU memory after the requested reserve")
    return cap


async def execute(backend, prompt, identifier, reserve_gib=7., limit_gib=17.):
    """Run the validated graph directly. No UI, API server or worker thread."""
    # Use the same loader as init_builtin_extra_nodes with a fixed subset of
    # upstream modules. Skip routes, partner nodes, plugins and the web UI.
    await backend.nodes.init_public_apis()
    extra = Path(backend.__file__).parent/"comfy_extras"
    for module in ("cond", "custom_sampler", "images", "marigold", "model_advanced", "seamless"):
        path = extra/f"nodes_{module}.py"
        if not await backend.nodes.load_custom_node(str(path), module_parent="comfy_extras"):
            raise ImportError(path.name)
    backend.comfy.model_management.set_cudnn_benchmark()
    execution, torch = backend.execution, backend.torch
    valid, why, outputs, errors = await execution.validate_prompt(identifier, prompt, None)
    if not valid or errors or len(outputs) != len(CHANNELS):
        raise ValueError(f"Invalid graph: {why}, {errors}")
    if not torch.cuda.is_available():
        raise RuntimeError("This pilot needs an NVIDIA GPU and a CUDA build of Torch")
    free, total = torch.cuda.mem_get_info()
    budget = gpu_budget(free, total, reserve_gib, limit_gib)
    torch.cuda.memory.set_per_process_memory_fraction(budget/total)
    print(f"Torch allocator limit {budget/2**30:.2f} GiB, free {free/2**30:.2f} GiB", flush=True)
    torch.cuda.reset_peak_memory_stats()

    class Events:
        client_id = None

        def send_sync(self, event, data, *args, **kwargs):
            if event == "execution_error":
                print(f"Failed at {data.get('node_type')} / {data.get('exception_type')}", flush=True)

    executor = execution.PromptExecutor(Events(), cache_type=execution.CacheType.CLASSIC,
                                        cache_args={"ram": 0, "ram_inactive": 0})
    torch.cuda.synchronize()
    start = time.monotonic()
    # Match the upstream prompt worker's outer context as well as the
    # executor's own context. The VAE fallback writes inference tensors.
    with torch.inference_mode():
        run = await executor.execute_async(prompt, identifier, execute_outputs=sorted(outputs, key=int))
    torch.cuda.synchronize()
    elapsed = time.monotonic()-start
    if not run.success or set(run.history_result["outputs"]) != set(outputs):
        raise RuntimeError("Incomplete material job, see the execution log")
    return dict(graph_seconds=round(elapsed, 3), torch_version=str(torch.__version__),
                device=torch.cuda.get_device_name(0),
                free_before_bytes=free, total_bytes=total, torch_limit_bytes=budget,
                torch_reserved_bytes=torch.cuda.max_memory_reserved(),
                torch_allocated_bytes=torch.cuda.max_memory_allocated())


def inspect_maps(folder, side):
    report = {}
    for channel in CHANNELS:
        files = list(folder.glob(f"tatami_{channel}_*.png"))
        if len(files) != 1:
            raise ValueError(f"Expected one PNG for {channel}")
        path, = files
        with path.open("rb") as stream:
            header = stream.read(26)
        channels = 2 if channel in ("basecolor", "normal") else 0
        if header[24:] != bytes((16 if channel == "height" else 8, channels)):
            raise ValueError(f"Wrong bit depth or channel count: {channel}")
        with Image.open(path) as output:
            if output.format != "PNG" or output.size != (side, side):
                raise ValueError(f"Unexpected output size: {channel}")
            output.verify()
        report[channel] = dict(file=path.name, sha256=digest(path))
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--side", type=int, choices=SIDES, default=1024)
    parser.add_argument("--run", action="store_true", help="Run the optional local backend in this interpreter")
    parser.add_argument("--comfy", type=Path)
    parser.add_argument("--models", type=Path)
    parser.add_argument("--reserve-gib", type=float, default=7.)
    parser.add_argument("--limit-gib", type=float, default=17.,
                        help="Maximum Torch allocator size, also limited by free memory minus the reserve")
    args = parser.parse_args()
    dest = args.out.resolve()
    if args.run:
        if not (args.comfy and args.models):
            parser.error("--run requires --comfy and --models")
        checkout, models = args.comfy.resolve(strict=True), args.models.resolve(strict=True)
        validate_models(models, manifest()["files"])
    job, prompt = prepare(args.source.resolve(strict=True), dest, args.side)
    print(f"{len(prompt)} nodes in {dest/'api.json'}", flush=True)
    if args.run:
        backend = runtime(checkout, models, dest, args.reserve_gib)
        stats = asyncio.run(execute(backend, prompt, job["graph_sha256"], args.reserve_gib, args.limit_gib))
        results = inspect_maps(dest/"maps", args.side)
        dump(dest/"result.json", dict(**job, **stats, maps=results, reserve_gib=args.reserve_gib,
                                     runner_sha256=digest(Path(__file__)),
                                     comfy_commit=manifest()["comfy_commit"]))
        print(json.dumps(stats), flush=True)


if __name__ == "__main__":
    main()
