#![no_std]
#![no_main]

//! Delta: a fourth power station running on an STM32H563ZI Nucleo.
//!
//! The board joins the LAN over Ethernet (DHCP), produces a `power` record
//! once per second, declared as `power_reading@1` by default and as
//! `power_reading@2` when built with `--features v2`, using the same
//! `fleet-contracts` crate as the host stations and the hub, and serves it read-only over
//! AimX on TCP port 7001. The hub dials the board and mirrors `power` into its
//! own `delta` record, so the board needs no host address. The same records
//! are also served over the ST-LINK virtual COM port (USART3, 115200 baud). The `aimdb` CLI and
//! `aimdb mcp` reach it directly at `tcp://<board-ip>:7001`.

extern crate alloc;

use aimdb_core::AimDbBuilder;
use aimdb_core::remote::SecurityPolicy;
use aimdb_embassy_adapter::io::EmbassyUart;
use aimdb_embassy_adapter::net::EmbassyNet;
use aimdb_embassy_adapter::{EmbassyAdapter, EmbassyBufferType, EmbassyRecordRegistrarExtCustom};
use aimdb_serial_connector::SerialServer;
use aimdb_tcp_connector::TcpServer;
use defmt::*;
use embassy_executor::Spawner;
use embassy_net::StackResources;
use embassy_stm32::eth::{Ethernet, GenericPhy, PacketQueue};
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_stm32::peripherals::ETH;
use embassy_stm32::rng::Rng;
use embassy_stm32::usart::{BufferedUart, Config as UartConfig};
use embassy_stm32::{Config, bind_interrupts, eth, peripherals, rng, usart};
use embassy_time::{Duration, Ticker};
use fleet_contracts::{DELTA_BASE_WATTS, DELTA_PORT, GENERATION_LIMIT, simulate};
use schema::{POWER, VERSION, reading};
use static_cell::StaticCell;
use {defmt_rtt as _, panic_probe as _};

/// Concurrent AimX connections: the hub, a CLI watch and an MCP session.
const SOCKETS: usize = 3;
const SOCKET_BUFFER: usize = 2048;

#[global_allocator]
static ALLOCATOR: embedded_alloc::LlffHeap = embedded_alloc::LlffHeap::empty();

bind_interrupts!(struct Irqs {
    ETH => eth::InterruptHandler;
    RNG => rng::InterruptHandler<peripherals::RNG>;
    USART3 => usart::BufferedInterruptHandler<peripherals::USART3>;
});

type Device =
    Ethernet<'static, ETH, GenericPhy<embassy_stm32::eth::Sma<'static, peripherals::ETH_SMA>>>;

#[embassy_executor::task]
async fn net_task(mut runner: embassy_net::Runner<'static, Device>) -> ! {
    runner.run().await
}

/// The contract this build declares. Both versions come from `fleet-contracts`;
/// v2 converts with the same `Upgrade` step the hub uses.
#[cfg(not(feature = "v2"))]
mod schema {
    use fleet_contracts::{Key, POWER_V1, PowerReadingV1};
    pub const VERSION: u32 = 1;
    pub const POWER: Key<PowerReadingV1> = POWER_V1;
    pub fn reading(v: PowerReadingV1) -> Option<PowerReadingV1> {
        Some(v)
    }
}
#[cfg(feature = "v2")]
mod schema {
    use fleet_contracts::{Key, MigrationStep, POWER_V2, PowerReadingV1, PowerReadingV2, Upgrade};
    pub const VERSION: u32 = 2;
    pub const POWER: Key<PowerReadingV2> = POWER_V2;
    pub fn reading(v: PowerReadingV1) -> Option<PowerReadingV2> {
        Upgrade::up(v).ok()
    }
}

#[embassy_executor::task]
async fn station(db: &'static aimdb_core::AimDb, generation: u32, mut led: Output<'static>) {
    let mut ticker = Ticker::every(Duration::from_secs(1));
    for tick in 0..=u32::MAX {
        let Some(value) = reading(simulate(DELTA_BASE_WATTS, generation, tick)) else {
            warn!("reading out of range at tick {}", tick);
            continue;
        };
        if let Err(e) = db.produce(POWER, value) {
            warn!("produce failed: {}", Debug2Format(&e));
        }
        led.toggle();
        ticker.next().await;
    }
}

/// Logs the TCP endpoint once DHCP completes. Serial works without a network.
#[embassy_executor::task]
async fn announce(stack: embassy_net::Stack<'static>) {
    stack.wait_config_up().await;
    if let Some(config) = stack.config_v4() {
        info!("delta=tcp://{}:{}", config.address.address(), DELTA_PORT);
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    {
        use core::mem::MaybeUninit;
        const HEAP_SIZE: usize = 64 * 1024;
        static mut HEAP: [MaybeUninit<u8>; HEAP_SIZE] = [MaybeUninit::uninit(); HEAP_SIZE];
        unsafe { ALLOCATOR.init(core::ptr::addr_of_mut!(HEAP) as usize, HEAP_SIZE) }
    }

    // HSE 8 MHz from the ST-LINK MCO → PLL1 → 250 MHz, as in AimDB's H563 examples.
    let mut config = Config::default();
    {
        use embassy_stm32::rcc::*;
        use embassy_stm32::time::Hertz;
        config.rcc.hsi = None;
        config.rcc.hsi48 = Some(Default::default());
        config.rcc.hse = Some(Hse {
            freq: Hertz(8_000_000),
            mode: HseMode::BypassDigital,
        });
        config.rcc.pll1 = Some(Pll {
            source: PllSource::HSE,
            prediv: PllPreDiv::DIV2,
            mul: PllMul::MUL125,
            divp: Some(PllDiv::DIV2),
            divq: Some(PllDiv::DIV2),
            divr: None,
        });
        config.rcc.ahb_pre = AHBPrescaler::DIV1;
        config.rcc.apb1_pre = APBPrescaler::DIV1;
        config.rcc.apb2_pre = APBPrescaler::DIV1;
        config.rcc.apb3_pre = APBPrescaler::DIV1;
        config.rcc.sys = Sysclk::PLL1_P;
        config.rcc.voltage_scale = VoltageScale::Scale0;
    }
    let p = embassy_stm32::init(config);
    let led = Output::new(p.PB0, Level::Low, Speed::Low);

    let mut rng = Rng::new(p.RNG, Irqs);
    let mut seed = [0; 8];
    rng.fill_bytes(&mut seed);
    // A random boot generation keeps sample IDs distinct across resets.
    let mut generation = [0; 4];
    rng.fill_bytes(&mut generation);
    let generation = (u32::from_le_bytes(generation) % GENERATION_LIMIT).max(1);

    // A fixed, locally administered MAC keeps the DHCP lease (and so the
    // endpoint) stable across resets. Change it for a second board on the LAN.
    let mac_addr = [0x02, 0x00, 0x00, 0x74, 0x79, 0x66];
    static PACKETS: StaticCell<PacketQueue<4, 4>> = StaticCell::new();
    let device = Ethernet::new(
        PACKETS.init(PacketQueue::<4, 4>::new()),
        p.ETH,
        Irqs,
        p.PA1,
        p.PA7,
        p.PC4,
        p.PC5,
        p.PG13,
        p.PB15,
        p.PG11,
        mac_addr,
        p.ETH_SMA,
        p.PA2,
        p.PC1,
    );
    static RESOURCES: StaticCell<StackResources<{ SOCKETS + 2 }>> = StaticCell::new();
    let (stack, runner) = embassy_net::new(
        device,
        embassy_net::Config::dhcpv4(Default::default()),
        RESOURCES.init(StackResources::new()),
        u64::from_le_bytes(seed),
    );
    spawner.spawn(unwrap!(net_task(runner)));

    static BUFFERS: StaticCell<[[u8; SOCKET_BUFFER]; SOCKETS * 2]> = StaticCell::new();
    let [r0, t0, r1, t1, r2, t2] = BUFFERS.init([[0; SOCKET_BUFFER]; SOCKETS * 2]);
    let listener = EmbassyNet::listen(
        stack,
        DELTA_PORT,
        [(&mut r0[..], &mut t0[..]), (r1, t1), (r2, t2)],
    );

    // USART3 (PD8 TX, PD9 RX) is the ST-LINK virtual COM port: AimX over the
    // USB cable, for a host without a network path to the board.
    static UART_TX: StaticCell<[u8; 512]> = StaticCell::new();
    static UART_RX: StaticCell<[u8; 512]> = StaticCell::new();
    let mut uart_config = UartConfig::default();
    uart_config.baudrate = 115_200;
    let uart = unwrap!(BufferedUart::new(
        p.USART3,
        p.PD9,
        p.PD8,
        UART_TX.init([0; 512]),
        UART_RX.init([0; 512]),
        Irqs,
        uart_config,
    ));
    let (uart_tx, uart_rx) = uart.split();

    let mut builder = AimDbBuilder::new()
        .runtime(alloc::sync::Arc::new(EmbassyAdapter::default()))
        .instance_name("delta")
        .build_info(aimdb_build_info::section!())
        .with_connector(
            TcpServer::new(listener)
                .security_policy(SecurityPolicy::read_only())
                .max_connections(SOCKETS),
        )
        .with_connector(
            SerialServer::new(EmbassyUart::new(uart_rx, uart_tx))
                .security_policy(SecurityPolicy::read_only()),
        );
    builder.configure(POWER, |reg| {
        reg.buffer_sized::<1, 4>(EmbassyBufferType::SingleLatest)
            .with_remote_access();
    });
    static DB: StaticCell<aimdb_core::AimDb> = StaticCell::new();
    let (db, runner) = unwrap!(builder.build().await);
    let db = DB.init(db);
    spawner.spawn(unwrap!(station(db, generation, led)));

    info!(
        "delta: power_reading@{}, generation {}",
        VERSION, generation
    );
    info!("delta serves AimX on the ST-LINK serial port (115200 baud)");
    spawner.spawn(unwrap!(announce(stack)));
    runner.run().await;
}
