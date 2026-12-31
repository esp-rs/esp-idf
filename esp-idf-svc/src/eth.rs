use core::fmt::Debug;
use core::marker::PhantomData;
use core::time::Duration;
use core::{ffi, ops, ptr};

extern crate alloc;
use alloc::boxed::Box;
use alloc::sync::Arc;

use embedded_svc::eth::*;

#[cfg(any(
    esp_idf_eth_use_esp32_emac,
    any(
        esp_idf_eth_spi_ethernet_dm9051,
        esp_idf_eth_spi_ethernet_w5500,
        esp_idf_eth_spi_ethernet_ksz8851snl,
        // ESP-IDF 6.0+ managed components
        esp_idf_comp_espressif__dm9051_enabled,
        esp_idf_comp_espressif__w5500_enabled,
        esp_idf_comp_espressif__ksz8851snl_enabled,
        esp_idf_comp_espressif__w6100_enabled,
        esp_idf_comp_espressif__ch390_enabled,
        esp_idf_comp_espressif__enc28j60_enabled,
        esp_idf_comp_espressif__lan865x_enabled,
    )
))]
use crate::hal::gpio;
#[cfg(esp_idf_comp_espressif__ksz8863_enabled)]
use crate::hal::i2c;
#[cfg(any(
    esp_idf_eth_spi_ethernet_dm9051,
    esp_idf_comp_espressif__dm9051_enabled,
    esp_idf_eth_spi_ethernet_w5500,
    esp_idf_comp_espressif__w5500_enabled,
    esp_idf_eth_spi_ethernet_ksz8851snl,
    esp_idf_comp_espressif__ksz8851snl_enabled,
    esp_idf_comp_espressif__w6100_enabled,
    esp_idf_comp_espressif__ch390_enabled,
    esp_idf_comp_espressif__enc28j60_enabled,
    esp_idf_comp_espressif__lan865x_enabled,
    esp_idf_comp_espressif__ksz8863_enabled
))]
use crate::hal::{spi, units::Hertz};

use crate::sys::*;

use crate::eventloop::{
    EspEventDeserializer, EspEventLoop, EspEventSource, EspSubscription, EspSystemEventLoop, System,
};
use crate::handle::RawHandle;
#[cfg(esp_idf_comp_esp_netif_enabled)]
use crate::netif::*;
use crate::private::*;

#[cfg(esp_idf_eth_use_esp32_emac)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum RmiiEthChipset {
    /// Use the generic IEEE 802.3-compliant PHY driver.
    /// Available since ESP-IDF v5.4. On v6.0+, this is the only built-in option
    /// unless specific PHY components from esp-eth-drivers are included.
    #[cfg(esp_idf_version_at_least_5_4_0)]
    Generic,
    #[cfg(any(
        not(esp_idf_version_at_least_6_0_0),
        esp_idf_comp_espressif__ip101_enabled
    ))]
    IP101,
    #[cfg(any(
        not(esp_idf_version_at_least_6_0_0),
        esp_idf_comp_espressif__rtl8201_enabled
    ))]
    RTL8201,
    #[cfg(any(
        not(esp_idf_version_at_least_6_0_0),
        esp_idf_comp_espressif__lan87xx_enabled
    ))]
    LAN87XX,
    #[cfg(any(
        not(esp_idf_version_at_least_6_0_0),
        esp_idf_comp_espressif__dp83848_enabled
    ))]
    DP83848,
    #[cfg(esp_idf_version_major = "4")]
    KSZ8041,
    #[cfg(esp_idf_version = "4.4")]
    KSZ8081,
    #[cfg(all(
        not(esp_idf_version_major = "4"),
        any(
            not(esp_idf_version_at_least_6_0_0),
            esp_idf_comp_espressif__ksz80xx_enabled
        )
    ))]
    KSZ80XX,
    #[cfg(esp_idf_comp_espressif__adin1200_enabled)]
    ADIN1200,
    /// 10BASE-T1S. PLCA is set up with `esp_eth_ioctl` and the `LAN86XX_ETH_CMD_*` commands.
    #[cfg(esp_idf_comp_espressif__lan867x_enabled)]
    LAN867X,
    /// A gigabit PHY, used here over RMII. Strap the chip for RMII, or switch it
    /// with the `VSC8541_ETH_CMD_S_MAC_IFACE` ioctl before starting the driver.
    #[cfg(esp_idf_comp_espressif__vsc8541_enabled)]
    VSC8541,
}

/// The PHY of an RGMII link (see [`EthDriver::new_rgmii`]).
#[cfg(all(esp32s31, esp_idf_eth_use_esp32_emac))]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RgmiiEthChipset {
    /// Use the generic IEEE 802.3-compliant PHY driver.
    Generic,
    /// Strap the chip for RGMII, or switch it with the `VSC8541_ETH_CMD_S_MAC_IFACE`
    /// ioctl before starting the driver. The RGMII clock delays are set with the
    /// `VSC8541_ETH_CMD_S_RGMII_CLK_DELAY` ioctl.
    #[cfg(esp_idf_comp_espressif__vsc8541_enabled)]
    VSC8541,
    /// The RGMII clock delays are set with the `YT8531_ETH_CMD_S_RGMII_CLK_DELAY` ioctl,
    /// before starting the driver.
    #[cfg(esp_idf_comp_espressif__yt8531_enabled)]
    YT8531,
}

#[cfg(all(esp32, esp_idf_eth_use_esp32_emac))]
pub enum RmiiClockConfig<'d> {
    Input(gpio::Gpio0<'d>),
    OutputGpio0(gpio::Gpio0<'d>),
    /// This according to ESP-IDF is for "testing" only    
    OutputGpio16(gpio::Gpio16<'d>),
    OutputInvertedGpio17(gpio::Gpio17<'d>),
}

#[cfg(all(esp32, esp_idf_eth_use_esp32_emac))]
impl RmiiClockConfig<'_> {
    fn eth_mac_clock_config(&self) -> eth_mac_clock_config_t {
        #[cfg(not(esp_idf_version_at_least_6_0_0))]
        let rmii = match self {
            Self::Input(_) => eth_mac_clock_config_t__bindgen_ty_2 {
                clock_mode: emac_rmii_clock_mode_t_EMAC_CLK_EXT_IN,
                clock_gpio: emac_rmii_clock_gpio_t_EMAC_CLK_IN_GPIO,
            },
            Self::OutputGpio0(_) => eth_mac_clock_config_t__bindgen_ty_2 {
                clock_mode: emac_rmii_clock_mode_t_EMAC_CLK_OUT,
                clock_gpio: emac_rmii_clock_gpio_t_EMAC_APPL_CLK_OUT_GPIO,
            },
            Self::OutputGpio16(_) => eth_mac_clock_config_t__bindgen_ty_2 {
                clock_mode: emac_rmii_clock_mode_t_EMAC_CLK_OUT,
                clock_gpio: emac_rmii_clock_gpio_t_EMAC_CLK_OUT_GPIO,
            },
            Self::OutputInvertedGpio17(_) => eth_mac_clock_config_t__bindgen_ty_2 {
                clock_mode: emac_rmii_clock_mode_t_EMAC_CLK_OUT,
                clock_gpio: emac_rmii_clock_gpio_t_EMAC_CLK_OUT_180_GPIO,
            },
        };

        // In v6.0, clock_gpio is a plain int (GPIO number) instead of an enum
        #[cfg(esp_idf_version_at_least_6_0_0)]
        let rmii = match self {
            Self::Input(_) => eth_mac_clock_config_t__bindgen_ty_2 {
                clock_mode: emac_rmii_clock_mode_t_EMAC_CLK_EXT_IN,
                clock_gpio: 0,
            },
            Self::OutputGpio0(_) => eth_mac_clock_config_t__bindgen_ty_2 {
                clock_mode: emac_rmii_clock_mode_t_EMAC_CLK_OUT,
                clock_gpio: 0,
            },
            Self::OutputGpio16(_) => eth_mac_clock_config_t__bindgen_ty_2 {
                clock_mode: emac_rmii_clock_mode_t_EMAC_CLK_OUT,
                clock_gpio: 16,
            },
            Self::OutputInvertedGpio17(_) => eth_mac_clock_config_t__bindgen_ty_2 {
                clock_mode: emac_rmii_clock_mode_t_EMAC_CLK_OUT,
                clock_gpio: 17,
            },
        };

        eth_mac_clock_config_t { rmii }
    }
}

/// The 50 MHz RMII reference clock, on chips whose EMAC signals can be routed
/// to one of several pins (e.g. the ESP32-P4).
#[cfg(all(not(esp32), esp_idf_eth_use_esp32_emac))]
pub enum RmiiClockConfig<'d> {
    /// Input from the PHY or an external oscillator, on this pin.
    Input(gpio::AnyInputPin<'d>),
    /// Generated by the chip and output on `output`.
    ///
    /// With `input`, the clock is fed back into the EMAC through that pin,
    /// which the board wires to `output`. Without it, the chip must feed it
    /// internally: the ESP32-S31 can, the ESP32-P4 can't (creating the driver
    /// then fails).
    Output {
        output: gpio::AnyOutputPin<'d>,
        input: Option<gpio::AnyInputPin<'d>>,
    },
}

#[cfg(all(not(esp32), esp_idf_eth_use_esp32_emac))]
impl RmiiClockConfig<'_> {
    fn eth_mac_clock_config(&self) -> eth_mac_clock_config_t {
        use gpio::Pin;

        let (clock_mode, clock_gpio) = match self {
            Self::Input(pin) => (emac_rmii_clock_mode_t_EMAC_CLK_EXT_IN, pin.pin()),
            Self::Output { output, .. } => (emac_rmii_clock_mode_t_EMAC_CLK_OUT, output.pin()),
        };

        Self::rmii(clock_mode, clock_gpio as _)
    }

    /// The input the output clock is fed back through, if any.
    fn eth_mac_clock_config_out_in(&self) -> eth_mac_clock_config_t {
        use gpio::Pin;

        let clock_gpio = match self {
            Self::Output {
                input: Some(input), ..
            } => input.pin() as _,
            _ => -1,
        };

        Self::rmii(emac_rmii_clock_mode_t_EMAC_CLK_EXT_IN, clock_gpio)
    }

    fn rmii(clock_mode: emac_rmii_clock_mode_t, clock_gpio: i32) -> eth_mac_clock_config_t {
        eth_mac_clock_config_t {
            rmii: eth_mac_clock_config_t__bindgen_ty_2 {
                clock_mode,
                clock_gpio: clock_gpio as _,
            },
        }
    }
}

#[cfg(any(
    esp_idf_eth_spi_ethernet_dm9051,
    esp_idf_comp_espressif__dm9051_enabled,
    esp_idf_eth_spi_ethernet_w5500,
    esp_idf_comp_espressif__w5500_enabled,
    esp_idf_eth_spi_ethernet_ksz8851snl,
    esp_idf_comp_espressif__ksz8851snl_enabled,
    esp_idf_comp_espressif__w6100_enabled,
    esp_idf_comp_espressif__ch390_enabled,
    esp_idf_comp_espressif__enc28j60_enabled,
    esp_idf_comp_espressif__lan865x_enabled
))]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum SpiEthChipset {
    #[cfg(any(
        esp_idf_eth_spi_ethernet_dm9051,
        esp_idf_comp_espressif__dm9051_enabled
    ))]
    DM9051,
    /// With the `espressif/w6100` component in the build, the `espressif/w5500`
    /// component must be 2.x as well.
    #[cfg(any(esp_idf_eth_spi_ethernet_w5500, esp_idf_comp_espressif__w5500_enabled))]
    W5500,
    #[cfg(any(
        esp_idf_eth_spi_ethernet_ksz8851snl,
        esp_idf_comp_espressif__ksz8851snl_enabled
    ))]
    KSZ8851SNL,
    #[cfg(esp_idf_comp_espressif__w6100_enabled)]
    W6100,
    #[cfg(esp_idf_comp_espressif__ch390_enabled)]
    CH390,
    /// Needs the interrupt pin: polling is not supported.
    ///
    /// The chip has no auto-negotiation, so the link partner falls back to half duplex.
    /// For full duplex, set both ends to it (`ETH_CMD_S_DUPLEX_MODE` on this side).
    /// Revisions before B5 need an SPI clock of at least 8 MHz.
    #[cfg(esp_idf_comp_espressif__enc28j60_enabled)]
    ENC28J60,
    /// 10BASE-T1S. PLCA is set up with `esp_eth_ioctl` and the `LAN86XX_ETH_CMD_*` commands.
    #[cfg(esp_idf_comp_espressif__lan865x_enabled)]
    LAN865X,
}

/// Source/mechanism to use for getting notifications/events from the emac.
///
/// # Availability
///
/// Pre version `v5.1.4` of esp-idf, only an interrupt pin could be used as source:
///
/// - v4.4: <https://github.com/espressif/esp-idf/blob/e499576efdb086551abe309a72899302f82077b7/components/esp_eth/include/esp_eth_mac.h#L461-L464>
/// - v5.0: <https://github.com/espressif/esp-idf/blob/bcca689866db3dfda47f77670bf8df2a7ec94721/components/esp_eth/include/esp_eth_mac.h#L513-L517>
/// - v5.1.3: <https://github.com/espressif/esp-idf/blob/e7771c75bd1dbbfb7b3c5381be7e063b197c9734/components/esp_eth/include/esp_eth_mac.h#L612-L617>
/// - V5.2.0: <https://github.com/espressif/esp-idf/blob/11eaf41b37267ad7709c0899c284e3683d2f0b5e/components/esp_eth/include/esp_eth_mac.h#L612-L617>
///
/// Starting with `v5.1.4`, `v5.2.1` and `>= v5.3` the option of `poll_period_ms` became available:
/// - v5.1.4: <https://github.com/espressif/esp-idf/blob/d7b0a45ddbddbac53afb4fc28168f9f9259dbb79/components/esp_eth/include/esp_eth_mac.h#L614-L620>
/// - v5.2.1: <https://github.com/espressif/esp-idf/blob/a322e6bdad4b6675d4597fb2722eea2851ba88cb/components/esp_eth/include/esp_eth_mac.h#L614-L620>
/// - v5.3-dev: <https://github.com/espressif/esp-idf/blob/ea010f84ef878dda07146244e166930738c1c103/components/esp_eth/include/esp_eth_mac.h#L694-L700>
#[cfg(any(
    esp_idf_eth_spi_ethernet_dm9051,
    esp_idf_comp_espressif__dm9051_enabled,
    esp_idf_eth_spi_ethernet_w5500,
    esp_idf_comp_espressif__w5500_enabled,
    esp_idf_eth_spi_ethernet_ksz8851snl,
    esp_idf_comp_espressif__ksz8851snl_enabled,
    esp_idf_comp_espressif__w6100_enabled,
    esp_idf_comp_espressif__ch390_enabled,
    esp_idf_comp_espressif__enc28j60_enabled,
    esp_idf_comp_espressif__lan865x_enabled
))]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct SpiEventSource<'d> {
    #[cfg(not(any(
        esp_idf_version_major = "4",
        all(
            esp_idf_version_major = "5",
            any(
                esp_idf_version_minor = "0",
                all(esp_idf_version_minor = "1", esp_idf_version_patch = "0"),
                all(esp_idf_version_minor = "1", esp_idf_version_patch = "1"),
                all(esp_idf_version_minor = "1", esp_idf_version_patch = "2"),
                all(esp_idf_version_minor = "1", esp_idf_version_patch = "3"),
                all(esp_idf_version_minor = "2", esp_idf_version_patch = "0"),
            )
        ),
    )))]
    pub(crate) poll_interval_ms: u32,
    pub(crate) interrupt_pin: i32,
    _p: PhantomData<&'d mut ()>,
}

#[cfg(any(
    esp_idf_eth_spi_ethernet_dm9051,
    esp_idf_comp_espressif__dm9051_enabled,
    esp_idf_eth_spi_ethernet_w5500,
    esp_idf_comp_espressif__w5500_enabled,
    esp_idf_eth_spi_ethernet_ksz8851snl,
    esp_idf_comp_espressif__ksz8851snl_enabled,
    esp_idf_comp_espressif__w6100_enabled,
    esp_idf_comp_espressif__ch390_enabled,
    esp_idf_comp_espressif__enc28j60_enabled,
    esp_idf_comp_espressif__lan865x_enabled
))]
impl<'d> SpiEventSource<'d> {
    /// Instead of getting informed by an interrupt pin about updates/changes from the emac, the
    /// MCU polls the emac periodically for updates.
    ///
    /// In most cases, [`Self::interrupt`] should be used as it is more efficient.
    /// But this source makes e.g. sense if the interrupt pin of the emac is not connected to the MCU.
    #[cfg(not(any(
        esp_idf_version_major = "4",
        all(
            esp_idf_version_major = "5",
            any(
                esp_idf_version_minor = "0",
                all(esp_idf_version_minor = "1", esp_idf_version_patch = "0"),
                all(esp_idf_version_minor = "1", esp_idf_version_patch = "1"),
                all(esp_idf_version_minor = "1", esp_idf_version_patch = "2"),
                all(esp_idf_version_minor = "1", esp_idf_version_patch = "3"),
                all(esp_idf_version_minor = "2", esp_idf_version_patch = "0"),
            )
        ),
    )))]
    pub fn polling(interval: Duration) -> Result<Self, core::num::TryFromIntError> {
        let poll_interval_ms = interval.as_millis().try_into()?;

        Ok(Self {
            #[cfg(not(any(
                esp_idf_version_major = "4",
                all(
                    esp_idf_version_major = "5",
                    any(
                        esp_idf_version_minor = "0",
                        all(esp_idf_version_minor = "1", esp_idf_version_patch = "0"),
                        all(esp_idf_version_minor = "1", esp_idf_version_patch = "1"),
                        all(esp_idf_version_minor = "1", esp_idf_version_patch = "2"),
                        all(esp_idf_version_minor = "1", esp_idf_version_patch = "3"),
                        all(esp_idf_version_minor = "2", esp_idf_version_patch = "0"),
                    )
                ),
            )))]
            poll_interval_ms,
            interrupt_pin: -1,
            _p: PhantomData,
        })
    }

    /// Get status updates/changes from the emac by way of an interrupt pin.
    ///
    /// If the interrupt pin is not connected, see [`Self::polling`] for an alternative.
    pub fn interrupt(pin: impl gpio::InputPin + 'd) -> Self {
        Self {
            #[cfg(not(any(
                esp_idf_version_major = "4",
                all(
                    esp_idf_version_major = "5",
                    any(
                        esp_idf_version_minor = "0",
                        all(esp_idf_version_minor = "1", esp_idf_version_patch = "0"),
                        all(esp_idf_version_minor = "1", esp_idf_version_patch = "1"),
                        all(esp_idf_version_minor = "1", esp_idf_version_patch = "2"),
                        all(esp_idf_version_minor = "1", esp_idf_version_patch = "3"),
                        all(esp_idf_version_minor = "2", esp_idf_version_patch = "0"),
                    )
                ),
            )))]
            poll_interval_ms: 0,
            interrupt_pin: pin.pin() as _,
            _p: PhantomData,
        }
    }
}

type RawCallback<'a> = Box<dyn FnMut(EthFrame) + Send + 'a>;

struct UnsafeCallback<'a>(*mut RawCallback<'a>);

impl<'a> UnsafeCallback<'a> {
    #[allow(clippy::type_complexity)]
    fn from(boxed: &mut Box<RawCallback<'a>>) -> Self {
        Self(boxed.as_mut())
    }

    unsafe fn from_ptr(ptr: *mut ffi::c_void) -> Self {
        Self(ptr.cast())
    }

    fn as_ptr(&self) -> *mut ffi::c_void {
        self.0.cast()
    }

    unsafe fn call(&self, data: EthFrame) {
        let reference = self.0.as_mut().unwrap();

        (reference)(data);
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Status {
    Stopped,
    Started,
    Connected,
    Disconnected,
}

/// Configuration of an [`EthDriver`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct EthConfiguration {
    /// Stack size (in bytes) of the task which receives the Ethernet frames and runs the
    /// receive callbacks (see e.g. [`EthDriver::set_rx_callback`])
    pub rx_task_stack_size: usize,
    /// Priority of the task which receives the Ethernet frames
    pub rx_task_priority: u8,
}

impl EthConfiguration {
    /// Create a configuration with the default values.
    pub const fn new() -> Self {
        Self {
            #[cfg(esp_idf_version_major = "4")]
            rx_task_stack_size: 2048,
            #[cfg(not(esp_idf_version_major = "4"))]
            rx_task_stack_size: 4096,
            rx_task_priority: 15,
        }
    }
}

impl Default for EthConfiguration {
    fn default() -> Self {
        Self::new()
    }
}

pub struct RmiiEth;

#[cfg(all(esp32s31, esp_idf_eth_use_esp32_emac))]
pub struct RgmiiEth;

/// Port P3 of a [`Ksz8863`], the one wired to the EMAC.
#[cfg(esp_idf_comp_espressif__ksz8863_enabled)]
pub struct Ksz8863Eth;

/// Port P1 or P2 of a [`Ksz8863`].
#[cfg(esp_idf_comp_espressif__ksz8863_enabled)]
pub struct Ksz8863PortEth;

pub struct OpenEth;

pub struct SpiEth<T> {
    _driver: T,
    device: Option<spi_device_handle_t>,
}

impl<T> Drop for SpiEth<T> {
    fn drop(&mut self) {
        if let Some(device) = self.device {
            esp!(unsafe { spi_bus_remove_device(device) }).unwrap();

            ::log::info!("SpiEth dropped");
        }
    }
}

/// The speed of the Ethernet link
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Speed {
    /// 10 Mbps
    Mbps10,
    /// 100 Mbps
    Mbps100,
    /// 1000 Mbps
    #[cfg(esp_idf_version_at_least_6_1_0)]
    Mbps1000,
}

#[allow(non_upper_case_globals)]
impl TryFrom<eth_speed_t> for Speed {
    type Error = EspError;

    fn try_from(speed: eth_speed_t) -> Result<Self, Self::Error> {
        Ok(match speed {
            eth_speed_t_ETH_SPEED_10M => Self::Mbps10,
            eth_speed_t_ETH_SPEED_100M => Self::Mbps100,
            #[cfg(esp_idf_version_at_least_6_1_0)]
            eth_speed_t_ETH_SPEED_1000M => Self::Mbps1000,
            _ => Err(EspError::from_infallible::<ESP_ERR_NOT_SUPPORTED>())?,
        })
    }
}

/// The duplex mode of the Ethernet link
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Duplex {
    Half,
    Full,
}

#[allow(non_upper_case_globals)]
impl TryFrom<eth_duplex_t> for Duplex {
    type Error = EspError;

    fn try_from(duplex: eth_duplex_t) -> Result<Self, Self::Error> {
        Ok(match duplex {
            eth_duplex_t_ETH_DUPLEX_HALF => Self::Half,
            eth_duplex_t_ETH_DUPLEX_FULL => Self::Full,
            _ => Err(EspError::from_infallible::<ESP_ERR_NOT_SUPPORTED>())?,
        })
    }
}

/// This struct provides a safe wrapper over the ESP IDF Ethernet C driver.
///
/// The driver works on Layer 2 (Data Link) in the OSI model, in that it provides
/// facilities for sending and receiving ethernet packets over the built-in
/// RMII interface of `esp32` and/or via a dedicated SPI ethernet peripheral for all
/// other MCUs.
///
/// For most use cases, utilizing `EspEth` - which provides a networking (IP)
/// layer as well - should be preferred. Using `EthDriver` directly is beneficial
/// only when one would like to utilize a custom, non-STD network stack like `smoltcp`.
pub struct EthDriver<'d, T> {
    _flavor: T,
    handle: esp_eth_handle_t,
    mac: *mut esp_eth_mac_t,
    phy: *mut esp_eth_phy_t,
    status: Arc<mutex::Mutex<Status>>,
    _subscription: EspSubscription<'static, System>,
    callback: Option<Box<RawCallback<'d>>>,
    _p: PhantomData<&'d mut ()>,
}

#[cfg(all(esp32, esp_idf_eth_use_esp32_emac))]
impl<'d> EthDriver<'d, RmiiEth> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        mac: crate::hal::mac::MAC<'d>,
        rmii_rdx0: gpio::Gpio25<'d>,
        rmii_rdx1: gpio::Gpio26<'d>,
        rmii_crs_dv: gpio::Gpio27<'d>,
        rmii_mdc: impl gpio::OutputPin + 'd,
        rmii_txd1: gpio::Gpio22<'d>,
        rmii_tx_en: gpio::Gpio21<'d>,
        rmii_txd0: gpio::Gpio19<'d>,
        rmii_mdio: impl gpio::InputPin + gpio::OutputPin + 'd,
        rmii_ref_clk_config: RmiiClockConfig<'d>,
        rst: Option<impl gpio::OutputPin + 'd>,
        chipset: RmiiEthChipset,
        phy_addr: Option<u32>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        Self::new_rmii(
            mac,
            rmii_rdx0,
            rmii_rdx1,
            rmii_crs_dv,
            rmii_mdc,
            rmii_txd1,
            rmii_tx_en,
            rmii_txd0,
            rmii_mdio,
            rmii_ref_clk_config,
            rst,
            chipset,
            phy_addr,
            config,
            sysloop,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_rmii(
        _mac: crate::hal::mac::MAC<'d>,
        _rmii_rdx0: gpio::Gpio25<'d>,
        _rmii_rdx1: gpio::Gpio26<'d>,
        _rmii_crs_dv: gpio::Gpio27<'d>,
        rmii_mdc: impl gpio::OutputPin + 'd,
        _rmii_txd1: gpio::Gpio22<'d>,
        _rmii_tx_en: gpio::Gpio21<'d>,
        _rmii_txd0: gpio::Gpio19<'d>,
        rmii_mdio: impl gpio::InputPin + gpio::OutputPin + 'd,
        rmii_ref_clk_config: RmiiClockConfig<'d>,
        rst: Option<impl gpio::OutputPin + 'd>,
        chipset: RmiiEthChipset,
        phy_addr: Option<u32>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        let rst = rst.map(|rst| rst.pin() as _);

        let eth = Self::init(
            Self::rmii_mac(
                config,
                rmii_mdc.pin() as _,
                rmii_mdio.pin() as _,
                &rmii_ref_clk_config,
            ),
            Self::rmii_phy(chipset, rst, phy_addr)?,
            None,
            RmiiEth {},
            sysloop,
        )?;

        Ok(eth)
    }

    /// A link to another MAC over RMII, with no PHY in between: the EMAC of another
    /// chip, or a port of a switch IC which boots unmanaged.
    ///
    /// There is no SMI and no auto-negotiation, so both ends must use the same speed
    /// and duplex. This end starts at 100 Mbps full duplex; change it with the
    /// `ETH_CMD_S_SPEED` and `ETH_CMD_S_DUPLEX_MODE` ioctls.
    ///
    /// `rst`, if given, is pulsed low when the driver is created, e.g. to reset the switch IC.
    #[cfg(esp_idf_comp_espressif__eth_dummy_phy_enabled)]
    #[allow(clippy::too_many_arguments)]
    pub fn new_rmii_without_phy(
        _mac: crate::hal::mac::MAC<'d>,
        _rmii_rdx0: gpio::Gpio25<'d>,
        _rmii_rdx1: gpio::Gpio26<'d>,
        _rmii_crs_dv: gpio::Gpio27<'d>,
        _rmii_txd1: gpio::Gpio22<'d>,
        _rmii_tx_en: gpio::Gpio21<'d>,
        _rmii_txd0: gpio::Gpio19<'d>,
        rmii_ref_clk_config: RmiiClockConfig<'d>,
        rst: Option<impl gpio::OutputPin + 'd>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        let phy_cfg = Self::eth_phy_default_config(rst.map(|rst| rst.pin() as _), None);

        Self::init(
            Self::rmii_mac(config, -1, -1, &rmii_ref_clk_config),
            unsafe { esp_eth_phy_new_dummy(&phy_cfg) },
            None,
            RmiiEth {},
            sysloop,
        )
    }
}

#[cfg(all(not(esp32), esp_idf_eth_use_esp32_emac))]
impl<'d> EthDriver<'d, RmiiEth> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        mac: crate::hal::mac::MAC<'d>,
        rmii_rdx0: impl gpio::InputPin + 'd,
        rmii_rdx1: impl gpio::InputPin + 'd,
        rmii_crs_dv: impl gpio::InputPin + 'd,
        rmii_mdc: impl gpio::OutputPin + 'd,
        rmii_txd1: impl gpio::OutputPin + 'd,
        rmii_tx_en: impl gpio::OutputPin + 'd,
        rmii_txd0: impl gpio::OutputPin + 'd,
        rmii_mdio: impl gpio::InputPin + gpio::OutputPin + 'd,
        rmii_ref_clk_config: RmiiClockConfig<'d>,
        rst: Option<impl gpio::OutputPin + 'd>,
        chipset: RmiiEthChipset,
        phy_addr: Option<u32>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        Self::new_rmii(
            mac,
            rmii_rdx0,
            rmii_rdx1,
            rmii_crs_dv,
            rmii_mdc,
            rmii_txd1,
            rmii_tx_en,
            rmii_txd0,
            rmii_mdio,
            rmii_ref_clk_config,
            rst,
            chipset,
            phy_addr,
            config,
            sysloop,
        )
    }

    /// The data pins can be any the EMAC can be routed to; ESP-IDF rejects
    /// the others.
    #[allow(clippy::too_many_arguments)]
    pub fn new_rmii(
        _mac: crate::hal::mac::MAC<'d>,
        rmii_rdx0: impl gpio::InputPin + 'd,
        rmii_rdx1: impl gpio::InputPin + 'd,
        rmii_crs_dv: impl gpio::InputPin + 'd,
        rmii_mdc: impl gpio::OutputPin + 'd,
        rmii_txd1: impl gpio::OutputPin + 'd,
        rmii_tx_en: impl gpio::OutputPin + 'd,
        rmii_txd0: impl gpio::OutputPin + 'd,
        rmii_mdio: impl gpio::InputPin + gpio::OutputPin + 'd,
        rmii_ref_clk_config: RmiiClockConfig<'d>,
        rst: Option<impl gpio::OutputPin + 'd>,
        chipset: RmiiEthChipset,
        phy_addr: Option<u32>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        let rst = rst.map(|rst| rst.pin() as _);

        let data_pins = Self::rmii_data_pins(
            &rmii_rdx0,
            &rmii_rdx1,
            &rmii_crs_dv,
            &rmii_txd1,
            &rmii_tx_en,
            &rmii_txd0,
        );

        let eth = Self::init(
            Self::rmii_mac(
                config,
                rmii_mdc.pin() as _,
                rmii_mdio.pin() as _,
                &rmii_ref_clk_config,
                data_pins,
            ),
            Self::rmii_phy(chipset, rst, phy_addr)?,
            None,
            RmiiEth {},
            sysloop,
        )?;

        Ok(eth)
    }

    /// A link to another MAC over RMII, with no PHY in between: the EMAC of another
    /// chip, or a port of a switch IC which boots unmanaged.
    ///
    /// There is no SMI and no auto-negotiation, so both ends must use the same speed
    /// and duplex. This end starts at 100 Mbps full duplex; change it with the
    /// `ETH_CMD_S_SPEED` and `ETH_CMD_S_DUPLEX_MODE` ioctls.
    ///
    /// `rst`, if given, is pulsed low when the driver is created, e.g. to reset the switch IC.
    #[cfg(esp_idf_comp_espressif__eth_dummy_phy_enabled)]
    #[allow(clippy::too_many_arguments)]
    pub fn new_rmii_without_phy(
        _mac: crate::hal::mac::MAC<'d>,
        rmii_rdx0: impl gpio::InputPin + 'd,
        rmii_rdx1: impl gpio::InputPin + 'd,
        rmii_crs_dv: impl gpio::InputPin + 'd,
        rmii_txd1: impl gpio::OutputPin + 'd,
        rmii_tx_en: impl gpio::OutputPin + 'd,
        rmii_txd0: impl gpio::OutputPin + 'd,
        rmii_ref_clk_config: RmiiClockConfig<'d>,
        rst: Option<impl gpio::OutputPin + 'd>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        let data_pins = Self::rmii_data_pins(
            &rmii_rdx0,
            &rmii_rdx1,
            &rmii_crs_dv,
            &rmii_txd1,
            &rmii_tx_en,
            &rmii_txd0,
        );

        let phy_cfg = Self::eth_phy_default_config(rst.map(|rst| rst.pin() as _), None);

        Self::init(
            Self::rmii_mac(config, -1, -1, &rmii_ref_clk_config, data_pins),
            unsafe { esp_eth_phy_new_dummy(&phy_cfg) },
            None,
            RmiiEth {},
            sysloop,
        )
    }
}

#[cfg(all(esp32s31, esp_idf_eth_use_esp32_emac))]
impl<'d> EthDriver<'d, RgmiiEth> {
    /// Gigabit Ethernet over RGMII. The pins can be any the EMAC can be routed to;
    /// ESP-IDF rejects the others.
    ///
    /// `rgmii_tx_clk` outputs the transmit clock, `rgmii_rx_clk` takes the receive
    /// clock of the PHY. `phy_ref_clk`, if given, outputs a 50 MHz reference clock
    /// for a PHY without its own crystal.
    #[allow(clippy::too_many_arguments)]
    pub fn new_rgmii(
        _mac: crate::hal::mac::MAC<'d>,
        rgmii_tx_clk: impl gpio::OutputPin + 'd,
        rgmii_tx_ctl: impl gpio::OutputPin + 'd,
        rgmii_txd0: impl gpio::OutputPin + 'd,
        rgmii_txd1: impl gpio::OutputPin + 'd,
        rgmii_txd2: impl gpio::OutputPin + 'd,
        rgmii_txd3: impl gpio::OutputPin + 'd,
        rgmii_rx_clk: impl gpio::InputPin + 'd,
        rgmii_rx_ctl: impl gpio::InputPin + 'd,
        rgmii_rxd0: impl gpio::InputPin + 'd,
        rgmii_rxd1: impl gpio::InputPin + 'd,
        rgmii_rxd2: impl gpio::InputPin + 'd,
        rgmii_rxd3: impl gpio::InputPin + 'd,
        rgmii_mdc: impl gpio::OutputPin + 'd,
        rgmii_mdio: impl gpio::InputPin + gpio::OutputPin + 'd,
        phy_ref_clk: Option<impl gpio::OutputPin + 'd>,
        rst: Option<impl gpio::OutputPin + 'd>,
        chipset: RgmiiEthChipset,
        phy_addr: Option<u32>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        let mut esp32_config =
            Self::eth_esp32_emac_default_config(rgmii_mdc.pin() as _, rgmii_mdio.pin() as _);

        esp32_config.interface = eth_data_interface_t_EMAC_DATA_INTERFACE_RGMII;
        esp32_config.clock_config = eth_mac_clock_config_t {
            rgmii: eth_mac_clock_config_t__bindgen_ty_3 {
                clock_rx_gpio: rgmii_rx_clk.pin() as _,
                clock_tx_gpio: rgmii_tx_clk.pin() as _,
                clock_phy_ref_gpio: phy_ref_clk.map(|pin| pin.pin() as _).unwrap_or(-1),
            },
        };
        esp32_config.emac_dataif_gpio = eth_mac_dataif_gpio_config_t {
            rgmii: eth_mac_rgmii_gpio_config_t {
                tx_ctl_num: rgmii_tx_ctl.pin() as _,
                txd0_num: rgmii_txd0.pin() as _,
                txd1_num: rgmii_txd1.pin() as _,
                txd2_num: rgmii_txd2.pin() as _,
                txd3_num: rgmii_txd3.pin() as _,
                rx_ctl_num: rgmii_rx_ctl.pin() as _,
                rxd0_num: rgmii_rxd0.pin() as _,
                rxd1_num: rgmii_rxd1.pin() as _,
                rxd2_num: rgmii_rxd2.pin() as _,
                rxd3_num: rgmii_rxd3.pin() as _,
            },
        };
        // The ESP-IDF default for this chip
        esp32_config.dma_burst_len = eth_mac_dma_burst_len_t_ETH_DMA_BURST_LEN_16;

        let mac =
            unsafe { esp_eth_mac_new_esp32(&esp32_config, &Self::eth_mac_config(config, 0, 0)) };

        let phy_cfg = Self::eth_phy_default_config(rst.map(|rst| rst.pin() as _), phy_addr);

        let phy = match chipset {
            RgmiiEthChipset::Generic => unsafe { esp_eth_phy_new_generic(&phy_cfg) },
            #[cfg(esp_idf_comp_espressif__vsc8541_enabled)]
            RgmiiEthChipset::VSC8541 => unsafe { esp_eth_phy_new_vsc8541(&phy_cfg) },
            #[cfg(esp_idf_comp_espressif__yt8531_enabled)]
            RgmiiEthChipset::YT8531 => unsafe { esp_eth_phy_new_yt8531(&phy_cfg) },
        };

        Self::init(mac, phy, None, RgmiiEth {}, sysloop)
    }
}

/// Port P1 or P2 of a [`Ksz8863`].
#[cfg(esp_idf_comp_espressif__ksz8863_enabled)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Ksz8863Port {
    P1,
    P2,
}

/// A KSZ8863 switch: ports P1 and P2 have PHYs, port P3 is wired to the EMAC over RMII.
///
/// The ESP32 reaches the registers of the switch over SPI or I2C. Its SMI is not
/// IEEE 802.3 compliant, so the EMAC does not use SMI with it.
///
/// The traffic of the ESP32 goes through P3 ([`EthDriver::new_ksz8863`]). P1 and P2
/// can have drivers too ([`EthDriver::new_ksz8863_port`]), for their link state and
/// their configuration. The port mode of the ESP-IDF driver (P1 and P2 as two separate
/// interfaces) and its tail tagging are not supported.
///
/// The ESP-IDF driver keeps its state in globals, so only one `Ksz8863` can exist at a
/// time. It also links the new ESP-IDF I2C driver, even when SPI is used, and ESP-IDF
/// aborts at boot when the legacy I2C driver of `esp_idf_hal::i2c::I2cDriver` is
/// linked as well.
#[cfg(esp_idf_comp_espressif__ksz8863_enabled)]
pub struct Ksz8863<'d> {
    i2c_bus: i2c_master_bus_handle_t,
    _p: PhantomData<&'d mut ()>,
}

#[cfg(esp_idf_comp_espressif__ksz8863_enabled)]
impl<'d> Ksz8863<'d> {
    /// Reach the registers over SPI, as a device on the bus of `driver`.
    ///
    /// `rst`, if given, resets the switch.
    pub fn new_spi(
        driver: &'d spi::SpiDriver<'d>,
        cs: impl gpio::OutputPin + 'd,
        baudrate: Hertz,
        rst: Option<impl gpio::OutputPin + 'd>,
    ) -> Result<Self, EspError> {
        let mut spi_config = ksz8863_ctrl_spi_config_t {
            host_id: driver.host(),
            clock_speed_hz: baudrate.0 as _,
            spics_io_num: cs.pin() as _,
        };

        let mut config = ksz8863_ctrl_intf_config_t {
            host_mode: ksz8863_intf_mode_t_KSZ8863_SPI_MODE,
            __bindgen_anon_1: ksz8863_ctrl_intf_config_t__bindgen_ty_1 {
                spi_dev_config: &mut spi_config,
            },
        };

        Self::init(&mut config, ptr::null_mut(), rst)
    }

    /// Reach the registers over I2C, at the default address of the switch. The I2C
    /// bus is used for the switch only.
    ///
    /// `rst`, if given, resets the switch.
    pub fn new_i2c<I: i2c::I2c + 'd>(
        _i2c: I,
        sda: impl gpio::InputPin + gpio::OutputPin + 'd,
        scl: impl gpio::InputPin + gpio::OutputPin + 'd,
        baudrate: Hertz,
        rst: Option<impl gpio::OutputPin + 'd>,
    ) -> Result<Self, EspError> {
        let mut bus_config = i2c_master_bus_config_t {
            i2c_port: I::port() as _,
            sda_io_num: sda.pin() as _,
            scl_io_num: scl.pin() as _,
            __bindgen_anon_1: i2c_master_bus_config_t__bindgen_ty_1 {
                clk_source: soc_periph_i2c_clk_src_t_I2C_CLK_SRC_DEFAULT,
            },
            glitch_ignore_cnt: 7,
            ..Default::default()
        };
        bus_config.flags.set_enable_internal_pullup(1);

        let mut i2c_bus = ptr::null_mut();
        esp!(unsafe { i2c_new_master_bus(&bus_config, &mut i2c_bus) })?;

        let mut i2c_config = ksz8863_ctrl_i2c_config_t {
            dev_addr: KSZ8863_I2C_DEV_ADDR as _,
            scl_speed_hz: baudrate.0,
            i2c_port: I::port() as _,
            bus_handle: i2c_bus,
        };

        let mut config = ksz8863_ctrl_intf_config_t {
            host_mode: ksz8863_intf_mode_t_KSZ8863_I2C_MODE,
            __bindgen_anon_1: ksz8863_ctrl_intf_config_t__bindgen_ty_1 {
                i2c_dev_config: &mut i2c_config,
            },
        };

        Self::init(&mut config, i2c_bus, rst)
    }

    fn init(
        config: &mut ksz8863_ctrl_intf_config_t,
        i2c_bus: i2c_master_bus_handle_t,
        rst: Option<impl gpio::OutputPin + 'd>,
    ) -> Result<Self, EspError> {
        if let Err(err) = esp!(unsafe { ksz8863_ctrl_intf_init(config) }) {
            if !i2c_bus.is_null() {
                unsafe { i2c_del_master_bus(i2c_bus) };
            }

            return Err(err);
        }

        // From here on, dropping `this` releases the control interface and the I2C bus
        let this = Self {
            i2c_bus,
            _p: PhantomData,
        };

        esp!(unsafe { ksz8863_hw_reset(rst.map(|rst| rst.pin() as _).unwrap_or(-1)) })?;

        Ok(this)
    }
}

#[cfg(esp_idf_comp_espressif__ksz8863_enabled)]
impl Drop for Ksz8863<'_> {
    fn drop(&mut self) {
        esp!(unsafe { ksz8863_ctrl_intf_deinit() }).unwrap();

        if !self.i2c_bus.is_null() {
            esp!(unsafe { i2c_del_master_bus(self.i2c_bus) }).unwrap();
        }
    }
}

#[cfg(esp_idf_comp_espressif__ksz8863_enabled)]
unsafe impl Send for Ksz8863<'_> {}

// Not declared in the headers of the component
#[cfg(esp_idf_comp_espressif__ksz8863_enabled)]
extern "C" {
    fn ksz8863_ctrl_intf_deinit() -> esp_err_t;
}

#[cfg(all(esp32, esp_idf_comp_espressif__ksz8863_enabled))]
impl<'d> EthDriver<'d, Ksz8863Eth> {
    /// Port P3 of `switch`, which carries the traffic of the ESP32.
    ///
    /// Settings of P3 which depend on the board, e.g. `ksz8863_p3_rmii_internal_clk`,
    /// take the raw handle of this driver.
    #[allow(clippy::too_many_arguments)]
    pub fn new_ksz8863(
        _switch: &'d Ksz8863<'d>,
        _mac: crate::hal::mac::MAC<'d>,
        _rmii_rdx0: gpio::Gpio25<'d>,
        _rmii_rdx1: gpio::Gpio26<'d>,
        _rmii_crs_dv: gpio::Gpio27<'d>,
        _rmii_txd1: gpio::Gpio22<'d>,
        _rmii_tx_en: gpio::Gpio21<'d>,
        _rmii_txd0: gpio::Gpio19<'d>,
        rmii_ref_clk_config: RmiiClockConfig<'d>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        Self::init_ksz8863(
            Self::rmii_mac(config, -1, -1, &rmii_ref_clk_config),
            // The PHY of P3
            -1,
            Ksz8863Eth {},
            sysloop,
        )
    }
}

#[cfg(all(not(esp32), esp_idf_comp_espressif__ksz8863_enabled))]
impl<'d> EthDriver<'d, Ksz8863Eth> {
    /// Port P3 of `switch`, which carries the traffic of the ESP32. The data pins can
    /// be any the EMAC can be routed to; ESP-IDF rejects the others.
    ///
    /// Settings of P3 which depend on the board, e.g. `ksz8863_p3_rmii_internal_clk`,
    /// take the raw handle of this driver.
    #[allow(clippy::too_many_arguments)]
    pub fn new_ksz8863(
        _switch: &'d Ksz8863<'d>,
        _mac: crate::hal::mac::MAC<'d>,
        rmii_rdx0: impl gpio::InputPin + 'd,
        rmii_rdx1: impl gpio::InputPin + 'd,
        rmii_crs_dv: impl gpio::InputPin + 'd,
        rmii_txd1: impl gpio::OutputPin + 'd,
        rmii_tx_en: impl gpio::OutputPin + 'd,
        rmii_txd0: impl gpio::OutputPin + 'd,
        rmii_ref_clk_config: RmiiClockConfig<'d>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        let data_pins = Self::rmii_data_pins(
            &rmii_rdx0,
            &rmii_rdx1,
            &rmii_crs_dv,
            &rmii_txd1,
            &rmii_tx_en,
            &rmii_txd0,
        );

        Self::init_ksz8863(
            Self::rmii_mac(config, -1, -1, &rmii_ref_clk_config, data_pins),
            // The PHY of P3
            -1,
            Ksz8863Eth {},
            sysloop,
        )
    }
}

#[cfg(esp_idf_comp_espressif__ksz8863_enabled)]
impl<'d> EthDriver<'d, Ksz8863PortEth> {
    /// Port P1 or P2 of `switch`, for its link state and its configuration with the
    /// `KSZ8863_ETH_CMD_*` ioctls. The traffic of the ESP32 goes through P3, so this
    /// driver neither sends nor receives frames.
    ///
    /// Dropping the driver powers down the PHY of the port.
    pub fn new_ksz8863_port(
        _switch: &'d Ksz8863<'d>,
        port: Ksz8863Port,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        let port_num = match port {
            Ksz8863Port::P1 => KSZ8863_PORT_1,
            Ksz8863Port::P2 => KSZ8863_PORT_2,
        } as i32;

        let pmac_cfg = ksz8863_eth_mac_config_t {
            port_num,
            pmac_mode: pmac_ksz8863_mode_t_KSZ8863_SWITCH_MODE,
        };

        Self::init_ksz8863(
            unsafe { esp_eth_mac_new_ksz8863(&pmac_cfg, &Self::eth_mac_config(config, 0, 0)) },
            // The PHYs of P1 and P2 have the numbers of their ports as addresses
            port_num,
            Ksz8863PortEth {},
            sysloop,
        )
    }
}

#[cfg(esp_idf_comp_espressif__ksz8863_enabled)]
impl<'d, T> EthDriver<'d, T> {
    fn init_ksz8863(
        mac: *mut esp_eth_mac_t,
        phy_addr: i32,
        flavor: T,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        // No reset pin: `Ksz8863` resets the switch
        let phy_cfg = eth_phy_config_t {
            phy_addr,
            ..Self::eth_phy_default_config(None, None)
        };

        let cfg = esp_eth_config_t {
            read_phy_reg: Some(ksz8863_phy_reg_read),
            write_phy_reg: Some(ksz8863_phy_reg_write),
            ..Self::eth_default_config(mac, unsafe { esp_eth_phy_new_ksz8863(&phy_cfg) })
        };

        Self::init_with_config(cfg, None, flavor, sysloop)
    }
}

#[cfg(esp_idf_eth_use_esp32_emac)]
impl<'d, T> EthDriver<'d, T> {
    fn rmii_phy(
        chipset: RmiiEthChipset,
        reset: Option<i32>,
        phy_addr: Option<u32>,
    ) -> Result<*mut esp_eth_phy_t, EspError> {
        let phy_cfg = Self::eth_phy_default_config(reset, phy_addr);

        // In ESP-IDF v6.0+, specific PHY functions were moved to the external
        // esp-eth-drivers component (https://github.com/espressif/esp-eth-drivers).
        // If the component is included, use the specific function.
        // A generic driver is always available since v5.4.0, and can be used as fallback.
        let phy = match chipset {
            #[cfg(esp_idf_version_at_least_5_4_0)]
            RmiiEthChipset::Generic => unsafe { esp_eth_phy_new_generic(&phy_cfg) },
            #[cfg(any(
                not(esp_idf_version_at_least_6_0_0),
                esp_idf_comp_espressif__ip101_enabled
            ))]
            RmiiEthChipset::IP101 => unsafe { esp_eth_phy_new_ip101(&phy_cfg) },
            #[cfg(any(
                not(esp_idf_version_at_least_6_0_0),
                esp_idf_comp_espressif__rtl8201_enabled
            ))]
            RmiiEthChipset::RTL8201 => unsafe { esp_eth_phy_new_rtl8201(&phy_cfg) },
            #[cfg(any(
                not(esp_idf_version_at_least_6_0_0),
                esp_idf_comp_espressif__lan87xx_enabled
            ))]
            RmiiEthChipset::LAN87XX => unsafe { esp_eth_phy_new_lan87xx(&phy_cfg) },
            #[cfg(any(
                not(esp_idf_version_at_least_6_0_0),
                esp_idf_comp_espressif__dp83848_enabled
            ))]
            RmiiEthChipset::DP83848 => unsafe { esp_eth_phy_new_dp83848(&phy_cfg) },
            #[cfg(esp_idf_version_major = "4")]
            RmiiEthChipset::KSZ8041 => unsafe { esp_eth_phy_new_ksz8041(&phy_cfg) },
            #[cfg(esp_idf_version = "4.4")]
            RmiiEthChipset::KSZ8081 => unsafe { esp_eth_phy_new_ksz8081(&phy_cfg) },
            #[cfg(all(
                not(esp_idf_version_major = "4"),
                any(
                    not(esp_idf_version_at_least_6_0_0),
                    esp_idf_comp_espressif__ksz80xx_enabled
                )
            ))]
            RmiiEthChipset::KSZ80XX => unsafe { esp_eth_phy_new_ksz80xx(&phy_cfg) },
            #[cfg(esp_idf_comp_espressif__adin1200_enabled)]
            RmiiEthChipset::ADIN1200 => unsafe { esp_eth_phy_new_adin1200(&phy_cfg) },
            #[cfg(esp_idf_comp_espressif__lan867x_enabled)]
            RmiiEthChipset::LAN867X => unsafe { esp_eth_phy_new_lan867x(&phy_cfg) },
            #[cfg(esp_idf_comp_espressif__vsc8541_enabled)]
            RmiiEthChipset::VSC8541 => unsafe { esp_eth_phy_new_vsc8541(&phy_cfg) },
        };

        Ok(phy)
    }

    fn rmii_mac(
        config: &EthConfiguration,
        mdc: i32,
        mdio: i32,
        clk_config: &RmiiClockConfig<'d>,
        #[cfg(not(esp32))] data_pins: eth_mac_rmii_gpio_config_t,
    ) -> *mut esp_eth_mac_t {
        #[cfg(esp_idf_version_major = "4")]
        let mac = {
            let mut config = Self::eth_mac_config(config, mdc, mdio);

            config.clock_config = clk_config.eth_mac_clock_config();

            unsafe { esp_eth_mac_new_esp32(&config) }
        };

        #[cfg(not(esp_idf_version_major = "4"))]
        let mac = {
            let mut esp32_config = Self::eth_esp32_emac_default_config(mdc, mdio);
            esp32_config.clock_config = clk_config.eth_mac_clock_config();

            #[cfg(not(esp32))]
            {
                esp32_config.emac_dataif_gpio = eth_mac_dataif_gpio_config_t { rmii: data_pins };
                esp32_config.clock_config_out_in = clk_config.eth_mac_clock_config_out_in();
            }

            let config = Self::eth_mac_config(config, mdc, mdio);

            unsafe { esp_eth_mac_new_esp32(&esp32_config, &config) }
        };

        mac
    }

    #[cfg(not(esp32))]
    fn rmii_data_pins(
        rxd0: &impl gpio::Pin,
        rxd1: &impl gpio::Pin,
        crs_dv: &impl gpio::Pin,
        txd1: &impl gpio::Pin,
        tx_en: &impl gpio::Pin,
        txd0: &impl gpio::Pin,
    ) -> eth_mac_rmii_gpio_config_t {
        eth_mac_rmii_gpio_config_t {
            tx_en_num: tx_en.pin() as _,
            txd0_num: txd0.pin() as _,
            txd1_num: txd1.pin() as _,
            crs_dv_num: crs_dv.pin() as _,
            rxd0_num: rxd0.pin() as _,
            rxd1_num: rxd1.pin() as _,
        }
    }

    #[cfg(any(
        esp_idf_version = "5.0",
        esp_idf_version = "5.1",
        esp_idf_version = "5.2"
    ))]
    fn eth_esp32_emac_default_config(mdc: i32, mdio: i32) -> eth_esp32_emac_config_t {
        eth_esp32_emac_config_t {
            smi_mdc_gpio_num: mdc,
            smi_mdio_gpio_num: mdio,
            interface: eth_data_interface_t_EMAC_DATA_INTERFACE_RMII,
            ..Default::default()
        }
    }

    #[cfg(esp_idf_version = "5.3")]
    fn eth_esp32_emac_default_config(mdc: i32, mdio: i32) -> eth_esp32_emac_config_t {
        eth_esp32_emac_config_t {
            __bindgen_anon_1: eth_esp32_emac_config_t__bindgen_ty_1 {
                __bindgen_anon_1: eth_esp32_emac_config_t__bindgen_ty_1__bindgen_ty_1 {
                    smi_mdc_gpio_num: mdc,
                    smi_mdio_gpio_num: mdio,
                },
            },
            interface: eth_data_interface_t_EMAC_DATA_INTERFACE_RMII,
            ..Default::default()
        }
    }

    #[cfg(all(esp_idf_version_at_least_5_4_0, not(esp_idf_version_at_least_6_0_0)))]
    fn eth_esp32_emac_default_config(mdc: i32, mdio: i32) -> eth_esp32_emac_config_t {
        eth_esp32_emac_config_t {
            __bindgen_anon_1: eth_esp32_emac_config_t__bindgen_ty_1 {
                smi_gpio: emac_esp_smi_gpio_config_t {
                    mdc_num: mdc,
                    mdio_num: mdio,
                },
            },
            interface: eth_data_interface_t_EMAC_DATA_INTERFACE_RMII,
            ..Default::default()
        }
    }

    // In v6.0, __bindgen_anon_1 wrapper was removed; smi_gpio is a direct field
    #[cfg(esp_idf_version_at_least_6_0_0)]
    fn eth_esp32_emac_default_config(mdc: i32, mdio: i32) -> eth_esp32_emac_config_t {
        eth_esp32_emac_config_t {
            smi_gpio: emac_esp_smi_gpio_config_t {
                mdc_num: mdc,
                mdio_num: mdio,
            },
            interface: eth_data_interface_t_EMAC_DATA_INTERFACE_RMII,
            ..Default::default()
        }
    }
}

#[cfg(esp_idf_eth_use_openeth)]
impl<'d> EthDriver<'d, OpenEth> {
    pub fn new(
        mac: crate::hal::mac::MAC<'d>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        Self::new_openeth(mac, config, sysloop)
    }

    pub fn new_openeth(
        _mac: crate::hal::mac::MAC<'d>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        let eth = Self::init(
            unsafe { esp_eth_mac_new_openeth(&Self::eth_mac_config(config, 0, 0)) },
            unsafe { esp_eth_phy_new_dp83848(&Self::eth_phy_default_config(None, None)) },
            None,
            OpenEth {},
            sysloop,
        )?;

        Ok(eth)
    }
}

#[cfg(any(
    esp_idf_eth_spi_ethernet_dm9051,
    esp_idf_comp_espressif__dm9051_enabled,
    esp_idf_eth_spi_ethernet_w5500,
    esp_idf_comp_espressif__w5500_enabled,
    esp_idf_eth_spi_ethernet_ksz8851snl,
    esp_idf_comp_espressif__ksz8851snl_enabled,
    esp_idf_comp_espressif__w6100_enabled,
    esp_idf_comp_espressif__ch390_enabled,
    esp_idf_comp_espressif__enc28j60_enabled,
    esp_idf_comp_espressif__lan865x_enabled
))]
impl<'d, T> EthDriver<'d, SpiEth<T>>
where
    T: core::borrow::Borrow<spi::SpiDriver<'d>>,
{
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        driver: T,
        int: impl gpio::InputPin + 'd,
        cs: Option<impl gpio::OutputPin + 'd>,
        rst: Option<impl gpio::OutputPin + 'd>,
        chipset: SpiEthChipset,
        baudrate: Hertz,
        mac_addr: Option<&[u8; 6]>,
        phy_addr: Option<u32>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        Self::new_spi(
            driver, int, cs, rst, chipset, baudrate, mac_addr, phy_addr, config, sysloop,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_spi(
        driver: T,
        int: impl gpio::InputPin + 'd,
        cs: Option<impl gpio::OutputPin + 'd>,
        rst: Option<impl gpio::OutputPin + 'd>,
        chipset: SpiEthChipset,
        baudrate: Hertz,
        mac_addr: Option<&[u8; 6]>,
        phy_addr: Option<u32>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        Self::new_spi_with_event_source(
            driver,
            SpiEventSource::interrupt(int),
            cs,
            rst,
            chipset,
            baudrate,
            mac_addr,
            phy_addr,
            config,
            sysloop,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_spi_with_event_source(
        driver: T,
        event_source: SpiEventSource<'d>,
        cs: Option<impl gpio::OutputPin + 'd>,
        rst: Option<impl gpio::OutputPin + 'd>,
        chipset: SpiEthChipset,
        baudrate: Hertz,
        mac_addr: Option<&[u8; 6]>,
        phy_addr: Option<u32>,
        config: &EthConfiguration,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        let (mac, phy, device) = Self::init_spi(
            config,
            driver.borrow().host(),
            chipset,
            baudrate,
            event_source.interrupt_pin,
            #[cfg(not(any(
                esp_idf_version_major = "4",
                all(
                    esp_idf_version_major = "5",
                    any(
                        esp_idf_version_minor = "0",
                        all(esp_idf_version_minor = "1", esp_idf_version_patch = "0"),
                        all(esp_idf_version_minor = "1", esp_idf_version_patch = "1"),
                        all(esp_idf_version_minor = "1", esp_idf_version_patch = "2"),
                        all(esp_idf_version_minor = "1", esp_idf_version_patch = "3"),
                        all(esp_idf_version_minor = "2", esp_idf_version_patch = "0"),
                    )
                ),
            )))]
            event_source.poll_interval_ms,
            cs.map(|pin| pin.pin() as _),
            rst.map(|pin| pin.pin() as _),
            phy_addr,
        )?;

        let eth = Self::init(
            mac,
            phy,
            mac_addr,
            SpiEth {
                _driver: driver,
                device,
            },
            sysloop,
        )?;

        Ok(eth)
    }

    #[allow(clippy::unnecessary_literal_unwrap, clippy::too_many_arguments)]
    fn init_spi(
        config: &EthConfiguration,
        host: spi_host_device_t,
        chipset: SpiEthChipset,
        baudrate: Hertz,
        int_gpio_num: i32,
        #[cfg(not(any(
            esp_idf_version_major = "4",
            all(
                esp_idf_version_major = "5",
                any(
                    esp_idf_version_minor = "0",
                    all(esp_idf_version_minor = "1", esp_idf_version_patch = "0"),
                    all(esp_idf_version_minor = "1", esp_idf_version_patch = "1"),
                    all(esp_idf_version_minor = "1", esp_idf_version_patch = "2"),
                    all(esp_idf_version_minor = "1", esp_idf_version_patch = "3"),
                    all(esp_idf_version_minor = "2", esp_idf_version_patch = "0"),
                )
            ),
        )))]
        poll_period_ms: u32,
        cs: Option<i32>,
        rst: Option<i32>,
        phy_addr: Option<u32>,
    ) -> Result<
        (
            *mut esp_eth_mac_t,
            *mut esp_eth_phy_t,
            Option<spi_device_handle_t>,
        ),
        EspError,
    > {
        crate::hal::gpio::enable_isr_service()?;

        let mac_cfg = Self::eth_mac_config(config, 0, 0);
        let phy_cfg = Self::eth_phy_default_config(rst, phy_addr);

        let (mac, phy, spi_handle) = match chipset {
            #[cfg(any(
                esp_idf_eth_spi_ethernet_dm9051,
                esp_idf_comp_espressif__dm9051_enabled
            ))]
            SpiEthChipset::DM9051 => {
                let spi_devcfg = Self::get_spi_conf(cs, 1, 7, baudrate);

                #[cfg(esp_idf_version_major = "4")]
                let spi_handle = Some(Self::init_spi_device(host, &spi_devcfg)?);

                #[cfg(not(esp_idf_version_major = "4"))]
                let spi_handle = None;

                #[cfg(esp_idf_version_major = "4")]
                let dm9051_cfg = eth_dm9051_config_t {
                    spi_hdl: spi_handle.unwrap() as *mut _,
                    int_gpio_num,
                };

                #[cfg(not(esp_idf_version_major = "4"))]
                #[allow(clippy::needless_update)]
                let dm9051_cfg = eth_dm9051_config_t {
                    spi_host_id: host,
                    spi_devcfg: &spi_devcfg as *const _ as *mut _,
                    int_gpio_num,
                    #[cfg(not(any(
                        esp_idf_version_major = "4",
                        all(
                            esp_idf_version_major = "5",
                            any(
                                esp_idf_version_minor = "0",
                                all(esp_idf_version_minor = "1", esp_idf_version_patch = "0"),
                                all(esp_idf_version_minor = "1", esp_idf_version_patch = "1"),
                                all(esp_idf_version_minor = "1", esp_idf_version_patch = "2"),
                                all(esp_idf_version_minor = "1", esp_idf_version_patch = "3"),
                                all(esp_idf_version_minor = "2", esp_idf_version_patch = "0"),
                            )
                        ),
                    )))]
                    poll_period_ms,
                    #[cfg(not(any(
                        esp_idf_version_major = "4",
                        all(
                            esp_idf_version_major = "5",
                            any(esp_idf_version_minor = "0", esp_idf_version_minor = "1")
                        ),
                    )))]
                    custom_spi_driver: eth_spi_custom_driver_config_t::default(),
                    ..Default::default()
                };

                let mac = unsafe { esp_eth_mac_new_dm9051(&dm9051_cfg, &mac_cfg) };
                let phy = unsafe { esp_eth_phy_new_dm9051(&phy_cfg) };

                (mac, phy, spi_handle)
            }
            #[cfg(any(esp_idf_eth_spi_ethernet_w5500, esp_idf_comp_espressif__w5500_enabled))]
            SpiEthChipset::W5500 => {
                let spi_devcfg = Self::get_spi_conf(cs, 16, 8, baudrate);

                #[cfg(esp_idf_version_major = "4")]
                let spi_handle = Some(Self::init_spi_device(host, &spi_devcfg)?);

                #[cfg(not(esp_idf_version_major = "4"))]
                let spi_handle = None;

                #[cfg(esp_idf_version_major = "4")]
                let w5500_cfg = eth_w5500_config_t {
                    spi_hdl: spi_handle.unwrap() as *mut _,
                    int_gpio_num,
                };

                // Version 2.x of the `espressif/w5500` component nests the common
                // fields in `base`. Of the W5500 versions, only 2.x pulls in `wiznet_common`.
                #[cfg(all(
                    esp_idf_comp_espressif__w5500_enabled,
                    esp_idf_comp_espressif__wiznet_common_enabled
                ))]
                #[allow(clippy::needless_update)]
                let w5500_cfg = eth_w5500_config_t {
                    base: eth_wiznet_config_t {
                        int_gpio_num,
                        poll_period_ms,
                        spi_host_id: host,
                        spi_devcfg: &spi_devcfg as *const _ as *mut _,
                        custom_spi_driver: eth_spi_custom_driver_config_t::default(),
                    },
                    ..Default::default()
                };

                #[cfg(all(
                    not(esp_idf_version_major = "4"),
                    not(all(
                        esp_idf_comp_espressif__w5500_enabled,
                        esp_idf_comp_espressif__wiznet_common_enabled
                    ))
                ))]
                #[allow(clippy::needless_update)]
                let w5500_cfg = eth_w5500_config_t {
                    spi_host_id: host,
                    spi_devcfg: &spi_devcfg as *const _ as *mut _,
                    int_gpio_num,
                    #[cfg(not(any(
                        esp_idf_version_major = "4",
                        all(
                            esp_idf_version_major = "5",
                            any(
                                esp_idf_version_minor = "0",
                                all(esp_idf_version_minor = "1", esp_idf_version_patch = "0"),
                                all(esp_idf_version_minor = "1", esp_idf_version_patch = "1"),
                                all(esp_idf_version_minor = "1", esp_idf_version_patch = "2"),
                                all(esp_idf_version_minor = "1", esp_idf_version_patch = "3"),
                                all(esp_idf_version_minor = "2", esp_idf_version_patch = "0"),
                            )
                        ),
                    )))]
                    poll_period_ms,
                    #[cfg(not(any(
                        esp_idf_version_major = "4",
                        all(
                            esp_idf_version_major = "5",
                            any(esp_idf_version_minor = "0", esp_idf_version_minor = "1")
                        ),
                    )))]
                    custom_spi_driver: eth_spi_custom_driver_config_t::default(),
                    ..Default::default()
                };

                let mac = unsafe { esp_eth_mac_new_w5500(&w5500_cfg, &mac_cfg) };
                let phy = unsafe { esp_eth_phy_new_w5500(&phy_cfg) };

                (mac, phy, spi_handle)
            }
            #[cfg(any(
                esp_idf_eth_spi_ethernet_ksz8851snl,
                esp_idf_comp_espressif__ksz8851snl_enabled
            ))]
            SpiEthChipset::KSZ8851SNL => {
                let spi_devcfg = Self::get_spi_conf(cs, 0, 0, baudrate);

                #[cfg(esp_idf_version_major = "4")]
                let spi_handle = Some(Self::init_spi_device(host, &spi_devcfg)?);

                #[cfg(not(esp_idf_version_major = "4"))]
                let spi_handle = None;

                #[cfg(esp_idf_version_major = "4")]
                let ksz8851snl_cfg = eth_ksz8851snl_config_t {
                    spi_hdl: spi_handle.unwrap() as *mut _,
                    int_gpio_num,
                };

                #[cfg(not(esp_idf_version_major = "4"))]
                #[allow(clippy::needless_update)]
                let ksz8851snl_cfg = eth_ksz8851snl_config_t {
                    spi_host_id: host,
                    spi_devcfg: &spi_devcfg as *const _ as *mut _,
                    int_gpio_num,
                    #[cfg(not(any(
                        esp_idf_version_major = "4",
                        all(
                            esp_idf_version_major = "5",
                            any(
                                esp_idf_version_minor = "0",
                                all(esp_idf_version_minor = "1", esp_idf_version_patch = "0"),
                                all(esp_idf_version_minor = "1", esp_idf_version_patch = "1"),
                                all(esp_idf_version_minor = "1", esp_idf_version_patch = "2"),
                                all(esp_idf_version_minor = "1", esp_idf_version_patch = "3"),
                                all(esp_idf_version_minor = "2", esp_idf_version_patch = "0"),
                            )
                        ),
                    )))]
                    poll_period_ms,
                    #[cfg(not(any(
                        esp_idf_version_major = "4",
                        all(
                            esp_idf_version_major = "5",
                            any(esp_idf_version_minor = "0", esp_idf_version_minor = "1")
                        ),
                    )))]
                    custom_spi_driver: eth_spi_custom_driver_config_t::default(),
                    ..Default::default()
                };

                let mac = unsafe { esp_eth_mac_new_ksz8851snl(&ksz8851snl_cfg, &mac_cfg) };
                let phy = unsafe { esp_eth_phy_new_ksz8851snl(&phy_cfg) };

                // On ESP-IDF 4, the KSZ8851SNL MAC (unlike the other SPI MACs) removes the SPI
                // device it was given when it is deleted
                #[cfg(esp_idf_version_major = "4")]
                let spi_handle = spi_handle.filter(|_| mac.is_null());

                (mac, phy, spi_handle)
            }
            #[cfg(esp_idf_comp_espressif__w6100_enabled)]
            SpiEthChipset::W6100 => {
                let spi_devcfg = Self::get_spi_conf(cs, 16, 8, baudrate);

                #[allow(clippy::needless_update)]
                let w6100_cfg = eth_w6100_config_t {
                    base: eth_wiznet_config_t {
                        int_gpio_num,
                        poll_period_ms,
                        spi_host_id: host,
                        spi_devcfg: &spi_devcfg as *const _ as *mut _,
                        custom_spi_driver: eth_spi_custom_driver_config_t::default(),
                    },
                    ..Default::default()
                };

                let mac = unsafe { esp_eth_mac_new_w6100(&w6100_cfg, &mac_cfg) };
                let phy = unsafe { esp_eth_phy_new_w6100(&phy_cfg) };

                (mac, phy, None)
            }
            #[cfg(esp_idf_comp_espressif__ch390_enabled)]
            SpiEthChipset::CH390 => {
                let spi_devcfg = Self::get_spi_conf(cs, 1, 7, baudrate);

                let ch390_cfg = eth_ch390_config_t {
                    int_gpio_num,
                    poll_period_ms,
                    spi_host_id: host,
                    spi_devcfg: &spi_devcfg as *const _ as *mut _,
                    custom_spi_driver: eth_spi_custom_driver_config_t::default(),
                };

                let mac = unsafe { esp_eth_mac_new_ch390(&ch390_cfg, &mac_cfg) };
                let phy = unsafe { esp_eth_phy_new_ch390(&phy_cfg) };

                (mac, phy, None)
            }
            #[cfg(esp_idf_comp_espressif__enc28j60_enabled)]
            SpiEthChipset::ENC28J60 => {
                if int_gpio_num < 0 {
                    return Err(EspError::from_infallible::<ESP_ERR_NOT_SUPPORTED>());
                }

                let mut spi_devcfg = Self::get_spi_conf(cs, 3, 5, baudrate);
                // CS must stay asserted for at least 210 ns after a transaction
                spi_devcfg.cs_ena_posttrans =
                    (u64::from(baudrate.0) * 210).div_ceil(1_000_000_000) as _;

                let enc28j60_cfg = eth_enc28j60_config_t {
                    spi_host_id: host,
                    spi_devcfg: &spi_devcfg as *const _ as *mut _,
                    int_gpio_num,
                };

                // The chip has no auto-negotiation
                let phy_cfg = eth_phy_config_t {
                    autonego_timeout_ms: 0,
                    ..phy_cfg
                };

                let mac = unsafe { esp_eth_mac_new_enc28j60(&enc28j60_cfg, &mac_cfg) };
                let phy = unsafe { esp_eth_phy_new_enc28j60(&phy_cfg) };

                (mac, phy, None)
            }
            #[cfg(esp_idf_comp_espressif__lan865x_enabled)]
            SpiEthChipset::LAN865X => {
                // The driver rejects a command or an address phase
                let spi_devcfg = Self::get_spi_conf(cs, 0, 0, baudrate);

                #[allow(clippy::needless_update)]
                let lan865x_cfg = eth_lan865x_config_t {
                    spi_host_id: host,
                    spi_devcfg: &spi_devcfg as *const _ as *mut _,
                    int_gpio_num,
                    #[cfg(esp_idf_version_at_least_5_2_1)]
                    poll_period_ms,
                    custom_spi_driver: eth_spi_custom_driver_config_t::default(),
                    ..Default::default()
                };

                let mac = unsafe { esp_eth_mac_new_lan865x(&lan865x_cfg, &mac_cfg) };
                // `esp_eth_phy_new_lan865x` is a C macro for this function
                let phy = unsafe { esp_eth_phy_new_lan86xx(&phy_cfg) };

                (mac, phy, None)
            }
        };

        Ok((mac, phy, spi_handle))
    }

    fn get_spi_conf(
        cs: Option<i32>,
        command_bits: u8,
        address_bits: u8,
        baudrate: Hertz,
    ) -> spi_device_interface_config_t {
        spi_device_interface_config_t {
            command_bits,
            address_bits,
            mode: 0,
            clock_speed_hz: baudrate.0 as i32,
            spics_io_num: cs.unwrap_or(-1),
            queue_size: 20,
            ..Default::default()
        }
    }

    #[cfg(esp_idf_version_major = "4")]
    fn init_spi_device(
        host: spi_host_device_t,
        conf: &spi_device_interface_config_t,
    ) -> Result<spi_device_handle_t, EspError> {
        let mut spi_handle: spi_device_handle_t = ptr::null_mut();

        esp!(unsafe { spi_bus_add_device(host, conf, &mut spi_handle) })?;

        Ok(spi_handle)
    }
}

impl<'d, T> EthDriver<'d, T> {
    fn init(
        mac: *mut esp_eth_mac_t,
        phy: *mut esp_eth_phy_t,
        mac_addr: Option<&[u8; 6]>,
        flavor: T,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        Self::init_with_config(
            Self::eth_default_config(mac, phy),
            mac_addr,
            flavor,
            sysloop,
        )
    }

    fn init_with_config(
        cfg: esp_eth_config_t,
        mac_addr: Option<&[u8; 6]>,
        flavor: T,
        sysloop: EspSystemEventLoop,
    ) -> Result<Self, EspError> {
        let (mac, phy) = (cfg.mac, cfg.phy);

        // The MAC and the PHY are owned by the driver, hence they are deleted on failure as well
        let mut handle: esp_eth_handle_t = ptr::null_mut();
        if let Err(err) = esp!(unsafe { esp_eth_driver_install(&cfg, &mut handle) }) {
            unsafe { Self::delete_mac_phy(mac, phy) };

            return Err(err);
        }

        ::log::info!("Driver initialized");

        let (waitable, subscription) = match Self::subscribe(handle, &sysloop) {
            Ok(subscription) => subscription,
            Err(err) => {
                unsafe {
                    esp_eth_driver_uninstall(handle);
                    Self::delete_mac_phy(mac, phy);
                }

                return Err(err);
            }
        };

        // From here on, dropping `eth` releases the driver, the MAC and the PHY
        let eth = Self {
            handle,
            mac,
            phy,
            _flavor: flavor,
            status: waitable,
            _subscription: subscription,
            callback: None,
            _p: PhantomData,
        };

        if let Some(mac_addr) = mac_addr {
            esp!(unsafe {
                esp_eth_ioctl(
                    eth.handle,
                    esp_eth_io_cmd_t_ETH_CMD_S_MAC_ADDR,
                    mac_addr.as_ptr() as *mut _,
                )
            })?;

            ::log::info!("Attached MAC address: {mac_addr:?}");
        }

        ::log::info!("Initialization complete");

        Ok(eth)
    }

    /// Delete the MAC and the PHY of a driver which is not (or no longer) installed.
    ///
    /// `esp_eth_driver_uninstall` only de-initializes them; deleting them also releases their
    /// resources, e.g. the receive task of the MAC, or the SPI device of an SPI Ethernet MAC.
    unsafe fn delete_mac_phy(mac: *mut esp_eth_mac_t, phy: *mut esp_eth_phy_t) {
        if let Some(del) = mac.as_ref().and_then(|mac| mac.del) {
            del(mac);
        }

        if let Some(del) = phy.as_ref().and_then(|phy| phy.del) {
            del(phy);
        }
    }

    fn subscribe(
        handle: esp_eth_handle_t,
        sysloop: &EspEventLoop<System>,
    ) -> Result<(Arc<mutex::Mutex<Status>>, EspSubscription<'static, System>), EspError> {
        let status = Arc::new(mutex::Mutex::new(Status::Stopped));
        let s_status = status.clone();

        let handle = handle as usize;

        let subscription = sysloop.subscribe::<EthEvent, _>(move |event| {
            if event.is_for_handle(handle as _) {
                let mut guard = s_status.lock();

                match event {
                    EthEvent::Started(_) => *guard = Status::Started,
                    EthEvent::Stopped(_) => *guard = Status::Stopped,
                    EthEvent::Connected(_) => *guard = Status::Connected,
                    EthEvent::Disconnected(_) => *guard = Status::Disconnected,
                    EthEvent::Other(_) => (),
                }
            }
        })?;

        Ok((status, subscription))
    }

    pub fn is_started(&self) -> Result<bool, EspError> {
        let guard = self.status.lock();

        Ok(*guard == Status::Started
            || *guard == Status::Connected
            || *guard == Status::Disconnected)
    }

    pub fn is_connected(&self) -> Result<bool, EspError> {
        let guard = self.status.lock();

        Ok(*guard == Status::Connected)
    }

    /// Get the speed of the link, as negotiated with (or configured for) the link partner.
    pub fn get_speed(&self) -> Result<Speed, EspError> {
        let mut speed: eth_speed_t = 0;
        esp!(unsafe {
            esp_eth_ioctl(
                self.handle,
                esp_eth_io_cmd_t_ETH_CMD_G_SPEED,
                &mut speed as *mut _ as *mut _,
            )
        })?;

        speed.try_into()
    }

    /// Get the duplex mode of the link, as negotiated with (or configured for) the link partner.
    pub fn get_duplex(&self) -> Result<Duplex, EspError> {
        let mut duplex: eth_duplex_t = 0;
        esp!(unsafe {
            esp_eth_ioctl(
                self.handle,
                esp_eth_io_cmd_t_ETH_CMD_G_DUPLEX_MODE,
                &mut duplex as *mut _ as *mut _,
            )
        })?;

        duplex.try_into()
    }

    pub fn start(&mut self) -> Result<(), EspError> {
        esp!(unsafe { esp_eth_start(self.handle) })?;

        ::log::info!("Start requested");

        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), EspError> {
        ::log::info!("Stopping");

        let err = unsafe { esp_eth_stop(self.handle) };
        if err != ESP_ERR_INVALID_STATE {
            esp!(err)?;
        }

        ::log::info!("Stop requested");

        Ok(())
    }

    pub fn set_rx_callback<F>(&mut self, callback: F) -> Result<(), EspError>
    where
        F: FnMut(EthFrame) + Send + 'static,
    {
        self.internal_set_rx_callback(callback)
    }

    /// # Safety
    ///
    /// This method - in contrast to method `set_rx_callback` - allows the user to pass
    /// a non-static callback/closure. This enables users to borrow
    /// - in the closure - variables that live on the stack - or more generally - in the same
    ///   scope where the service is created.
    ///
    /// HOWEVER: care should be taken NOT to call `core::mem::forget()` on the service,
    /// as that would immediately lead to an UB (crash).
    /// Also note that forgetting the service might happen with `Rc` and `Arc`
    /// when circular references are introduced: <https://github.com/rust-lang/rust/issues/24456>
    ///
    /// The reason is that the closure is actually sent to a hidden ESP IDF thread.
    /// This means that if the service is forgotten, Rust is free to e.g. unwind the stack
    /// and the closure now owned by this other thread will end up with references to variables that no longer exist.
    ///
    /// The destructor of the service takes care - prior to the service being dropped and e.g.
    /// the stack being unwind - to remove the closure from the hidden thread and destroy it.
    /// Unfortunately, when the service is forgotten, the un-subscription does not happen
    /// and invalid references are left dangling.
    ///
    /// This "local borrowing" will only be possible to express in a safe way once/if `!Leak` types
    /// are introduced to Rust (i.e. the impossibility to "forget" a type and thus not call its destructor).
    pub unsafe fn set_nonstatic_rx_callback<F>(&mut self, callback: F) -> Result<(), EspError>
    where
        F: FnMut(EthFrame) + Send + 'd,
    {
        self.internal_set_rx_callback(callback)
    }

    fn internal_set_rx_callback<F>(&mut self, callback: F) -> Result<(), EspError>
    where
        F: FnMut(EthFrame) + Send + 'd,
    {
        let _ = self.stop();

        let mut callback: Box<RawCallback> = Box::new(Box::new(callback));

        let unsafe_callback = UnsafeCallback::from(&mut callback);

        esp!(unsafe {
            esp_eth_update_input_path(self.handle(), Some(Self::handle), unsafe_callback.as_ptr())
        })?;

        self.callback = Some(callback);

        Ok(())
    }

    pub fn send(&mut self, frame: &[u8]) -> Result<(), EspError> {
        esp!(unsafe {
            esp_eth_transmit(self.handle(), frame.as_ptr() as *mut _, frame.len() as _)
        })?;

        Ok(())
    }

    unsafe extern "C" fn handle(
        _handle: esp_eth_handle_t,
        buf: *mut u8,
        len: u32,
        event_handler_arg: *mut ffi::c_void,
    ) -> esp_err_t {
        UnsafeCallback::from_ptr(event_handler_arg as *mut _).call(EthFrame::new(buf, len));

        ESP_OK
    }

    fn clear_all(&mut self) -> Result<(), EspError> {
        let _ = self.stop(); // Driver might be stopped already

        unsafe {
            esp!(esp_eth_driver_uninstall(self.handle))?;
            Self::delete_mac_phy(self.mac, self.phy);
        }

        ::log::info!("Driver deinitialized");

        Ok(())
    }

    /// Enables or disables promiscuous mode for the [`EthDriver`].
    ///
    /// When promiscuous mode is enabled, the driver captures all Ethernet frames
    /// on the network, regardless of their destination MAC address. This is useful for
    /// debugging or monitoring purposes.
    pub fn set_promiscuous(&mut self, state: bool) -> Result<(), EspError> {
        esp!(unsafe {
            esp_eth_ioctl(
                self.handle(),
                esp_eth_io_cmd_t_ETH_CMD_S_PROMISCUOUS,
                &raw const state as *mut _,
            )
        })?;

        if state {
            ::log::info!("Driver set in promiscuous mode");
        } else {
            ::log::info!("Driver set in non-promiscuous mode");
        }

        Ok(())
    }

    fn eth_default_config(mac: *mut esp_eth_mac_t, phy: *mut esp_eth_phy_t) -> esp_eth_config_t {
        esp_eth_config_t {
            mac,
            phy,
            check_link_period_ms: 2000,
            ..Default::default()
        }
    }

    #[allow(clippy::needless_update)]
    fn eth_phy_default_config(reset_pin: Option<i32>, phy_addr: Option<u32>) -> eth_phy_config_t {
        eth_phy_config_t {
            phy_addr: phy_addr.map(|a| a as i32).unwrap_or(ESP_ETH_PHY_ADDR_AUTO),
            reset_timeout_ms: 100,
            autonego_timeout_ms: 4000,
            reset_gpio_num: reset_pin.unwrap_or(-1),
            ..Default::default()
        }
    }

    #[cfg(esp_idf_version_major = "4")]
    fn eth_mac_config(config: &EthConfiguration, mdc: i32, mdio: i32) -> eth_mac_config_t {
        eth_mac_config_t {
            sw_reset_timeout_ms: 100,
            rx_task_stack_size: config.rx_task_stack_size as _,
            rx_task_prio: config.rx_task_priority as _,
            smi_mdc_gpio_num: mdc,
            smi_mdio_gpio_num: mdio,
            flags: 0,
            #[cfg(esp_idf_version = "4.4")]
            interface: eth_data_interface_t_EMAC_DATA_INTERFACE_RMII,
            ..Default::default()
        }
    }

    #[cfg(not(esp_idf_version_major = "4"))]
    fn eth_mac_config(config: &EthConfiguration, _mdc: i32, _mdio: i32) -> eth_mac_config_t {
        eth_mac_config_t {
            sw_reset_timeout_ms: 100,
            rx_task_stack_size: config.rx_task_stack_size as _,
            rx_task_prio: config.rx_task_priority as _,
            flags: 0,
        }
    }
}

impl<T> Eth for EthDriver<'_, T> {
    type Error = EspError;

    fn start(&mut self) -> Result<(), Self::Error> {
        EthDriver::start(self)
    }

    fn stop(&mut self) -> Result<(), Self::Error> {
        EthDriver::stop(self)
    }

    fn is_started(&self) -> Result<bool, Self::Error> {
        EthDriver::is_started(self)
    }

    fn is_connected(&self) -> Result<bool, Self::Error> {
        EthDriver::is_connected(self)
    }
}

unsafe impl<T> Send for EthDriver<'_, T> {}

impl<T> Drop for EthDriver<'_, T> {
    fn drop(&mut self) {
        self.clear_all().unwrap();

        ::log::info!("EthDriver dropped");
    }
}

impl<T> RawHandle for EthDriver<'_, T> {
    type Handle = esp_eth_handle_t;

    fn handle(&self) -> Self::Handle {
        self.handle
    }
}

pub struct EthFrame {
    buf: *mut u8,
    len: u32,
}

unsafe impl Send for EthFrame {}

impl EthFrame {
    const unsafe fn new(buf: *mut u8, len: u32) -> Self {
        Self { buf, len }
    }

    pub const fn as_slice(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.buf, self.len as _) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.buf, self.len as _) }
    }
}

impl ops::Deref for EthFrame {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.buf, self.len as _) }
    }
}

impl ops::DerefMut for EthFrame {
    fn deref_mut(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.buf, self.len as _) }
    }
}

impl Drop for EthFrame {
    fn drop(&mut self) {
        unsafe { free(self.buf.cast()) };
    }
}

/// `EspEth` wraps an `EthDriver` Data Link layer instance, and binds the OSI
/// Layer 3 (network) facilities of ESP IDF to it.
///
/// In other words, it connects the ESP IDF ethernet Netif interface to the
/// ethernet driver. This allows users to utilize the Rust STD APIs for working with
/// TCP and UDP sockets.
///
/// This struct should be the default option for an ethernet driver in all use cases
/// but the niche one where bypassing the ESP IDF Netif and lwIP stacks is
/// desirable. E.g., using `smoltcp` or other custom IP stacks on top of the
/// ESP IDF ethernet peripheral.
#[cfg(esp_idf_comp_esp_netif_enabled)]
pub struct EspEth<'d, T> {
    glue_handle: *mut esp_eth_netif_glue_t,
    netif: EspNetif,
    driver: EthDriver<'d, T>,
}

#[cfg(esp_idf_comp_esp_netif_enabled)]
impl<'d, T> EspEth<'d, T> {
    pub fn wrap(driver: EthDriver<'d, T>) -> Result<Self, EspError> {
        Self::wrap_all(driver, EspNetif::new(NetifStack::Eth)?)
    }

    pub fn wrap_all(driver: EthDriver<'d, T>, netif: EspNetif) -> Result<Self, EspError> {
        let mut this = Self {
            driver,
            netif,
            glue_handle: core::ptr::null_mut(),
        };

        this.attach_netif()?;

        Ok(this)
    }

    pub fn swap_netif(&mut self, netif: EspNetif) -> Result<EspNetif, EspError> {
        self.detach_netif()?;

        let old_netif = core::mem::replace(&mut self.netif, netif);

        self.attach_netif()?;

        Ok(old_netif)
    }

    pub fn driver(&self) -> &EthDriver<'d, T> {
        &self.driver
    }

    pub fn driver_mut(&mut self) -> &mut EthDriver<'d, T> {
        &mut self.driver
    }

    pub fn netif(&self) -> &EspNetif {
        &self.netif
    }

    pub fn netif_mut(&mut self) -> &mut EspNetif {
        &mut self.netif
    }

    pub fn start(&mut self) -> Result<(), EspError> {
        self.driver_mut().start()
    }

    pub fn stop(&mut self) -> Result<(), EspError> {
        self.driver_mut().stop()
    }

    pub fn is_started(&self) -> Result<bool, EspError> {
        self.driver().is_started()
    }

    pub fn is_connected(&self) -> Result<bool, EspError> {
        self.driver().is_connected()
    }

    /// Get the speed of the link, as negotiated with (or configured for) the link partner.
    pub fn get_speed(&self) -> Result<Speed, EspError> {
        self.driver().get_speed()
    }

    /// Get the duplex mode of the link, as negotiated with (or configured for) the link partner.
    pub fn get_duplex(&self) -> Result<Duplex, EspError> {
        self.driver().get_duplex()
    }

    pub fn is_up(&self) -> Result<bool, EspError> {
        Ok(self.is_connected()? && self.netif().is_up()?)
    }

    fn attach_netif(&mut self) -> Result<(), EspError> {
        let _ = self.driver.stop();

        let glue_handle = unsafe { esp_eth_new_netif_glue(self.driver.handle()) };

        esp!(unsafe { esp_netif_attach(self.netif.handle(), glue_handle as *mut _) })?;

        self.glue_handle = glue_handle;

        Ok(())
    }

    fn detach_netif(&mut self) -> Result<(), EspError> {
        let _ = self.driver.stop();

        esp!(unsafe { esp_eth_del_netif_glue(self.glue_handle as *mut _) })?;

        self.glue_handle = core::ptr::null_mut();

        Ok(())
    }
}

#[cfg(esp_idf_comp_esp_netif_enabled)]
impl<T> Drop for EspEth<'_, T> {
    fn drop(&mut self) {
        self.detach_netif().unwrap();

        ::log::info!("EspEth dropped");
    }
}

#[cfg(esp_idf_comp_esp_netif_enabled)]
unsafe impl<T> Send for EspEth<'_, T> {}

#[cfg(esp_idf_comp_esp_netif_enabled)]
impl<T> RawHandle for EspEth<'_, T> {
    type Handle = *mut esp_eth_netif_glue_t;

    fn handle(&self) -> Self::Handle {
        self.glue_handle
    }
}

#[cfg(esp_idf_comp_esp_netif_enabled)]
impl<T> Eth for EspEth<'_, T> {
    type Error = EspError;

    fn start(&mut self) -> Result<(), Self::Error> {
        EspEth::start(self)
    }

    fn stop(&mut self) -> Result<(), Self::Error> {
        EspEth::stop(self)
    }

    fn is_started(&self) -> Result<bool, Self::Error> {
        EspEth::is_started(self)
    }

    fn is_connected(&self) -> Result<bool, Self::Error> {
        EspEth::is_connected(self)
    }
}

#[cfg(esp_idf_comp_esp_netif_enabled)]
impl<T> NetifStatus for EspEth<'_, T> {
    fn is_up(&self) -> Result<bool, EspError> {
        EspEth::is_up(self)
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum EthEvent {
    Started(esp_eth_handle_t),
    Stopped(esp_eth_handle_t),
    Connected(esp_eth_handle_t),
    Disconnected(esp_eth_handle_t),

    /// An event ID not recognised by this version of the library was received.
    ///
    /// This variant is produced instead of panicking when an unknown event ID
    /// arrives, allowing applications to remain forward-compatible with
    /// ESP-IDF versions that introduce new Ethernet events.
    Other(i32),
}

unsafe impl Send for EthEvent {}

impl EthEvent {
    pub fn is_for(&self, raw_handle: impl RawHandle<Handle = esp_eth_handle_t>) -> bool {
        self.is_for_handle(raw_handle.handle())
    }

    pub fn is_for_handle(&self, handle: esp_eth_handle_t) -> bool {
        core::ptr::eq(self.handle(), handle)
    }

    pub fn handle(&self) -> esp_eth_handle_t {
        let handle = match self {
            Self::Started(handle) => *handle,
            Self::Stopped(handle) => *handle,
            Self::Connected(handle) => *handle,
            Self::Disconnected(handle) => *handle,
            Self::Other(_) => core::ptr::null_mut(),
        };

        handle as esp_eth_handle_t
    }
}

/// `ETHERNET_EVENT_CONNECTED` alone.
///
/// Handlers subscribed to a specific event run after the ones subscribed to all events of the
/// same source, and after the ones subscribed to that event earlier - such as the handler with
/// which ESP-IDF's Ethernet netif glue brings the netif up when the link comes up.
#[cfg(esp_idf_comp_esp_netif_enabled)]
struct EthConnectedEvent;

#[cfg(esp_idf_comp_esp_netif_enabled)]
unsafe impl EspEventSource for EthConnectedEvent {
    fn source() -> Option<&'static ffi::CStr> {
        EthEvent::source()
    }

    fn event_id() -> Option<i32> {
        Some(eth_event_t_ETHERNET_EVENT_CONNECTED as _)
    }
}

unsafe impl EspEventSource for EthEvent {
    fn source() -> Option<&'static ffi::CStr> {
        Some(unsafe { ffi::CStr::from_ptr(ETH_EVENT) })
    }
}

impl EspEventDeserializer for EthEvent {
    type Data<'a> = Self;

    #[allow(non_upper_case_globals, non_snake_case)]
    fn deserialize(data: &crate::eventloop::EspEvent) -> Self {
        let eth_handle_ref =
            unsafe { (data.payload.unwrap() as *const _ as *const esp_eth_handle_t).as_ref() };

        let event_id = data.event_id as u32;

        if event_id == eth_event_t_ETHERNET_EVENT_START {
            EthEvent::Started(*eth_handle_ref.unwrap() as _)
        } else if event_id == eth_event_t_ETHERNET_EVENT_STOP {
            EthEvent::Stopped(*eth_handle_ref.unwrap() as _)
        } else if event_id == eth_event_t_ETHERNET_EVENT_CONNECTED {
            EthEvent::Connected(*eth_handle_ref.unwrap() as _)
        } else if event_id == eth_event_t_ETHERNET_EVENT_DISCONNECTED {
            EthEvent::Disconnected(*eth_handle_ref.unwrap() as _)
        } else {
            ::log::warn!("EthEvent: unknown event ID {event_id}, ignoring");
            EthEvent::Other(event_id as i32)
        }
    }
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

pub struct BlockingEth<T> {
    eth: T,
    event_loop: crate::eventloop::EspSystemEventLoop,
}

impl<T> BlockingEth<T>
where
    T: Eth<Error = EspError>,
{
    pub fn wrap(eth: T, event_loop: EspSystemEventLoop) -> Result<Self, EspError> {
        Ok(Self { eth, event_loop })
    }

    pub fn eth(&self) -> &T {
        &self.eth
    }

    pub fn eth_mut(&mut self) -> &mut T {
        &mut self.eth
    }

    pub fn is_started(&self) -> Result<bool, EspError> {
        self.eth.is_started()
    }

    pub fn start(&mut self) -> Result<(), EspError> {
        self.eth.start()?;
        self.eth_wait_while(|| self.eth.is_started().map(|s| !s), None)
    }

    pub fn stop(&mut self) -> Result<(), EspError> {
        self.eth.stop()?;
        self.eth_wait_while(|| self.eth.is_started(), None)
    }

    pub fn is_connected(&self) -> Result<bool, EspError> {
        self.eth.is_connected()
    }

    pub fn wait_connected(&self) -> Result<(), EspError> {
        self.eth_wait_while(
            || self.eth.is_connected().map(|s| !s),
            Some(CONNECT_TIMEOUT),
        )
    }

    pub fn eth_wait_while<F: Fn() -> Result<bool, EspError>>(
        &self,
        matcher: F,
        timeout: Option<Duration>,
    ) -> Result<(), EspError> {
        let wait = crate::eventloop::Wait::new::<EthEvent>(&self.event_loop)?;

        wait.wait_while(matcher, timeout)
    }
}

#[cfg(esp_idf_comp_esp_netif_enabled)]
impl<T> BlockingEth<T>
where
    T: NetifStatus,
{
    pub fn is_up(&self) -> Result<bool, EspError> {
        self.eth.is_up()
    }

    pub fn wait_netif_up(&self) -> Result<(), EspError> {
        // With a static IP, the netif comes up together with the link, without ESP-IDF posting
        // an IP event, hence also wake up once the link is up
        let wait = crate::eventloop::Wait::new::<IpEvent>(&self.event_loop)?
            .also::<EthConnectedEvent>(&self.event_loop)?;

        wait.wait_while(|| self.eth.is_up().map(|s| !s), Some(CONNECT_TIMEOUT))
    }

    pub fn ip_wait_while<F: Fn() -> Result<bool, EspError>>(
        &self,
        matcher: F,
        timeout: Option<core::time::Duration>,
    ) -> Result<(), EspError> {
        let wait = crate::eventloop::Wait::new::<IpEvent>(&self.event_loop)?;

        wait.wait_while(matcher, timeout)
    }
}

impl<T> Eth for BlockingEth<T>
where
    T: Eth<Error = EspError>,
{
    type Error = EspError;

    fn is_started(&self) -> Result<bool, Self::Error> {
        BlockingEth::is_started(self)
    }

    fn is_connected(&self) -> Result<bool, Self::Error> {
        BlockingEth::is_connected(self)
    }

    fn start(&mut self) -> Result<(), Self::Error> {
        BlockingEth::start(self)
    }

    fn stop(&mut self) -> Result<(), Self::Error> {
        BlockingEth::stop(self)
    }
}

#[cfg(esp_idf_comp_esp_netif_enabled)]
impl<T> NetifStatus for BlockingEth<T>
where
    T: NetifStatus,
{
    fn is_up(&self) -> Result<bool, EspError> {
        BlockingEth::is_up(self)
    }
}

#[cfg(all(feature = "alloc", esp_idf_comp_esp_timer_enabled))]
pub struct AsyncEth<T> {
    pub(crate) eth: T,
    pub(crate) event_loop: crate::eventloop::EspSystemEventLoop,
    pub(crate) timer_service: crate::timer::EspTaskTimerService,
}

#[cfg(all(feature = "alloc", esp_idf_comp_esp_timer_enabled))]
impl<T> AsyncEth<T>
where
    T: Eth<Error = EspError>,
{
    pub fn wrap(
        eth: T,
        event_loop: EspSystemEventLoop,
        timer_service: crate::timer::EspTaskTimerService,
    ) -> Result<Self, EspError> {
        Ok(Self {
            eth,
            event_loop,
            timer_service,
        })
    }

    pub fn eth(&self) -> &T {
        &self.eth
    }

    pub fn eth_mut(&mut self) -> &mut T {
        &mut self.eth
    }

    pub fn is_started(&self) -> Result<bool, EspError> {
        self.eth.is_started()
    }

    pub fn is_connected(&self) -> Result<bool, EspError> {
        self.eth.is_connected()
    }

    pub async fn start(&mut self) -> Result<(), EspError> {
        self.eth.start()?;
        self.eth_wait_while(|this| this.eth.is_started().map(|s| !s), None)
            .await
    }

    pub async fn stop(&mut self) -> Result<(), EspError> {
        self.eth.stop()?;
        self.eth_wait_while(|this| this.eth.is_started(), None)
            .await
    }

    pub async fn wait_connected(&mut self) -> Result<(), EspError> {
        self.eth_wait_while(
            |this| this.eth.is_connected().map(|s| !s),
            Some(CONNECT_TIMEOUT),
        )
        .await
    }

    pub async fn eth_wait_while<F: FnMut(&mut Self) -> Result<bool, EspError>>(
        &mut self,
        mut matcher: F,
        timeout: Option<Duration>,
    ) -> Result<(), EspError> {
        let mut wait =
            crate::eventloop::AsyncWait::<EthEvent, _>::new(&self.event_loop, &self.timer_service)?;

        wait.wait_while(|| matcher(self), timeout).await
    }
}

#[cfg(all(feature = "alloc", esp_idf_comp_esp_timer_enabled))]
#[cfg(esp_idf_comp_esp_netif_enabled)]
impl<T> AsyncEth<T>
where
    T: NetifStatus,
{
    pub fn is_up(&self) -> Result<bool, EspError> {
        self.eth.is_up()
    }

    pub async fn wait_netif_up(&mut self) -> Result<(), EspError> {
        // With a static IP, the netif comes up together with the link, without ESP-IDF posting
        // an IP event, hence also wake up once the link is up
        let mut wait =
            crate::eventloop::AsyncWait::<IpEvent, _>::new(&self.event_loop, &self.timer_service)?
                .also::<EthConnectedEvent>(&self.event_loop)?;

        // Moving a `&mut` into the closure keeps the future `Send` without requiring the
        // netif status to be `Sync`
        let eth = &mut self.eth;

        wait.wait_while(move || eth.is_up().map(|s| !s), Some(CONNECT_TIMEOUT))
            .await
    }

    pub async fn ip_wait_while<F: FnMut(&mut Self) -> Result<bool, EspError>>(
        &mut self,
        mut matcher: F,
        timeout: Option<core::time::Duration>,
    ) -> Result<(), EspError> {
        let mut wait =
            crate::eventloop::AsyncWait::<IpEvent, _>::new(&self.event_loop, &self.timer_service)?;

        wait.wait_while(|| matcher(self), timeout).await
    }
}

#[cfg(all(feature = "alloc", esp_idf_comp_esp_timer_enabled))]
impl<T> embedded_svc::eth::asynch::Eth for AsyncEth<T>
where
    T: Eth<Error = EspError>,
{
    type Error = T::Error;

    async fn start(&mut self) -> Result<(), Self::Error> {
        AsyncEth::start(self).await
    }

    async fn stop(&mut self) -> Result<(), Self::Error> {
        AsyncEth::stop(self).await
    }

    async fn is_started(&self) -> Result<bool, Self::Error> {
        AsyncEth::is_started(self)
    }

    async fn is_connected(&self) -> Result<bool, Self::Error> {
        AsyncEth::is_connected(self)
    }
}

#[cfg(esp_idf_comp_esp_netif_enabled)]
impl<T> crate::netif::asynch::NetifStatus for EspEth<'_, T> {
    async fn is_up(&self) -> Result<bool, EspError> {
        EspEth::is_up(self)
    }
}

#[cfg(all(feature = "alloc", esp_idf_comp_esp_timer_enabled))]
#[cfg(esp_idf_comp_esp_netif_enabled)]
impl<T> crate::netif::asynch::NetifStatus for AsyncEth<T>
where
    T: NetifStatus,
{
    async fn is_up(&self) -> Result<bool, EspError> {
        AsyncEth::is_up(self)
    }
}
