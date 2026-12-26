# Hardware-aware GPU pricing

Activity-based rates below are estimates only. To spend credits on a verified vector job, see [fixed result pricing](#fixed-price-vector-results).

Activity-based price previews require positive rates for both GPU compute and installed VRAM. For example, a model requiring 20 GiB could fit on a 24 GiB card with 4,000 CUDA cores and exceed the VRAM on a 16 GiB card with 9,000 cores. For a workload that fits on both cards, their compute and memory price components can favor different boards. The final charge also depends on measured activity. These illustrative specifications do not identify a supported board.

An estimated GPU-active second is one second at 100% reported compute activity, or two seconds at 50%. The same definition applies across cards. A GPU activity preview selects an exact reviewed board and uses `cpu+gpu-active-v2`. Its signed quote specifies a compute unit price, a VRAM unit price and their combined price per active second. The CPU rate is separate.

The compute weight is the board's nominal FP32 peak at its reference boost clock, rounded once to the nearest whole TFLOP/s. The formula uses two FP32 operations per CUDA core per cycle. The memory weight is nominal installed GiB. Both weights come from the board table. Actual clocks, tensor-core performance, memory bandwidth and model throughput can differ. The contract uses board capacity for pricing and uses telemetry only for covered activity time.

| Board | CUDA cores | Reference boost | Compute weight | Installed memory |
| --- | ---: | ---: | ---: | ---: |
| GeForce RTX 4070 Ti | 7,680 | 2,610 MHz | 40 | 12 GiB |
| GeForce RTX 5070 Ti | 8,960 | 2,450 MHz | 44 | 16 GiB |

The board specifications are from NVIDIA. [RTX 4070 family](https://www.nvidia.com/en-us/geforce/graphics-cards/40-series/rtx-4070-family/) and [RTX 5070 family](https://www.nvidia.com/en-us/geforce/graphics-cards/50-series/rtx-5070-family/)

For example, at 2 microcredits per compute weight and 2 per installed GiB, the 4070 Ti costs `40 × 2 + 12 × 2 = 104` microcredits per estimated active second. The 5070 Ti costs `44 × 2 + 16 × 2 = 120`. These are example offer prices. Four seconds at 50% activity, three observed idle seconds and three unknown seconds produce two estimated active seconds on either board. The respective GPU charges would be 208 and 240 microcredits. The usage statement should show ten allocated seconds, seven covered seconds and three unknown seconds. The memory component uses the same activity interval and adds no idle reservation charge.

```sh
compute-cli gpu-rate rtx-5070-ti-16gb --compute-unit-rate 2 --vram-gib-rate 2
compute-cli validate examples/gpu-array.json
```

Unrecognized boards, unsupported meters and inconsistent totals cannot produce a valid board-specific quote. Historical flat quotes retain their original meaning. Activity-based price previews require the hardware breakdown. The coordinator and agent keep GPU activity billing closed pending a qualified driver, exclusive attribution and workload profile. Hardware declarations and signed telemetry alone cannot earn a payment.

## Fixed-price vector results

A separate `gpu-result-v1` quote purchases a verified result. It does not
use the activity price above. The completed vector job costs one credit,
divided among its tasks. Only accepted results earn their share. Both time
rates are zero. This mode requires explicit provider and operator opt-in,
recipient encryption, `vector-add/1` and zero retries. The client checks
the sum before approving delivery. This cannot attest to hardware identity.
