# AnovaRT

**[English](README.md) | 简体中文**

独立于 AnovaOS、以 Rust 为主要开发语言的开源嵌入式实时操作系统（RTOS）。

## 项目目标
- 自研模块化抢占式实时内核和寄存器级驱动。
- 可移植的架构层、芯片层与板级支持层。
- 主平台及当前唯一开发目标：STM32F103ZET6（Cortex-M3，512 KiB Flash，64 KiB SRAM）。
- 未来可选平台：树莓派 4B（AArch64）及其他开发板，仅规划，尚未实现或验证。
- 可选存储、Shell、图形系统及应用 SDK。

## 平台支持策略
当前仅对手头的 STM32 开发板进行开发、编译、烧录、调试与验收。保持通用接口可扩展，但未经维护者明确启用移植任务，不对次选平台进行实现、编译、模拟器或实机测试。次选平台不作为里程碑、CI 或发布的阻塞条件。

## 当前状态
M0 裸机固件已可为 Elite ME V6 编译，维护者确认[真机验收](docs/validation/M0-2026-11-28.md)通过。编译与烧录命令见[开发指南](docs/DEVELOPMENT.md)。

M1 的时钟、USART1、日志和 Panic 诊断已通过本地验证，维护者确认[真机验收](docs/validation/M1-2026-11-28.md)通过。`cargo m1-build` 默认使用 HSI，并在操作员确认板级参数前保持 USART1 引脚原状。

M2 增加 Cortex-M3 中断控制、1 ms SysTick 时基和终止式故障诊断。使用 `cargo m2-build` 构建。维护者确认[真机验收](docs/validation/M2-2026-11-28.md)通过。

M3 增加固定块内存池、可选 TLSF 堆和 MSP 栈诊断。使用 `cargo m3-build` 构建含 TLSF 的固件，使用 `cargo m3-no-heap-build` 构建无堆固件。本地验证已通过，维护者确认[真机验收](docs/validation/M3-startup-retest-2026-11-28.md#hardware-acceptance)通过。详见[内存管理概览](docs/memory/OVERVIEW.md)。

M4 增加带独立静态栈的协作式任务上下文、SVC 首任务启动和 PendSV 切换。使用 `cargo m4-build` 构建 TLSF 版，或用 `cargo m4-no-heap-build` 构建无堆版。本地验证和真机验收均已通过。详见 [M4 真机验收记录](docs/validation/M4-hardware-2026-11-28.md)。

M5 增加固定优先级抢占、五 Tick 同优先级轮转、阻塞和中断驱动的 Idle。使用 `cargo m5-build` 构建 TLSF 验证固件，或使用 `cargo m5-no-heap-build` 构建无堆版。详见[调度器概览](docs/scheduler/OVERVIEW.md)和[真机流程](docs/validation/M5-hardware-template.md)。真机验收状态见[进度追踪](docs/PROGRESS.md)。

M6 增加无需动态分配的同步原语，包括支持传递式优先级继承的互斥锁、信号量和事件标志组。使用 `cargo m6-build`（TLSF）或 `cargo m6-no-heap-build` 构建验证固件。详见[同步子系统设计](docs/sync/OVERVIEW.md)和[真机验收流程](docs/validation/M6-hardware-template.md)。

M7 新增有界消息队列、中断安全发送、单次和周期软件定时器。使用 `cargo m7-build`（TLSF）或 `cargo m7-no-heap-build` 构建。参见 [IPC 概览](docs/ipc/OVERVIEW.md)、[定时器概览](docs/timer/OVERVIEW.md)和[真机验收记录](docs/validation/M7-hardware-2026-11-29.md)。

M8 新增固定容量设备注册中心、事务式资源申请、独占设备句柄和 LED/USART1 适配器。使用 `cargo m8-build`（TLSF）或 `cargo m8-no-heap-build` 构建不启用 USART1 的固件。四种启用串口的配置已通过本地检查与真机验收。参见[设备模型概览](docs/device/OVERVIEW.md)与[真机验收记录](docs/validation/M8-hardware-2026-11-30.md)。

M9 增加 GPIO/EXTI 按键、ADC1、定时器/PWM 和蜂鸣器诊断。维护者已关闭 M9。蜂鸣器发声测试失败，ADC 独立测量和剩余可靠性验证留待后续处理。详见 [M9 真机验收记录](docs/validation/M9-hardware-2026-12-01.md)。

M10 开发中。V6 固件的 SPI2 和 I2C1 已接入设备注册表，支持多任务共享、优先级继承和 DMA 中断唤醒。I2C1 真机验证仍需外部上拉。详见 [M10 总线说明](docs/buses/OVERVIEW.md)。

M11 开发中。显示与触摸基础模块支持 RGB565 局部绘制、静态像素猫、触摸滤波与校准，以及经设备注册表读取的有界触摸事件。安全诊断固件在 STM32 调度器下运行。实际屏幕驱动需先识别当前安装的 LCD 和触摸模块。参见[显示概览](docs/display/OVERVIEW.md)与[触摸概览](docs/touch/OVERVIEW.md)。

## 项目文档
以下开发文档统一使用英语：
- [开发路线图](docs/ROADMAP.md)
- [进度追踪](docs/PROGRESS.md)
- [系统架构](docs/ARCHITECTURE.md)
- [开发指南](docs/DEVELOPMENT.md)
- [测试与验收](docs/TESTING.md)
- [平台支持策略与矩阵](docs/boards/README.md)
- [STM32F103ZE 开发板](docs/boards/stm32f103ze.md)
- [树莓派 4B（延期）](docs/boards/raspberry-pi-4b.md)
- [AI 开发规范](AGENTS.md)
- [贡献指南](CONTRIBUTING.md)
- [安全政策](SECURITY.md)

运行 `python scripts/check_progress.py` 校验里程碑记录。

## 分支
dev 为开发集成分支；main 保留稳定发布版本；功能分支从 dev 创建。

## 授权
采用 [Apache License 2.0](LICENSE)。在遵守协议的前提下，个人与商业使用均无需支付许可费用。保留适用的版权、许可证及 NOTICE 信息。第三方材料保留各自许可证。
