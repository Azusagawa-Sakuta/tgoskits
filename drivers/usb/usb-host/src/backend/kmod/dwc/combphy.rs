//! Rockchip RK3576 Naneng Combo PHY driver (USB 3.0 mode).
//!
//! Ported from Linux `drivers/phy/rockchip/phy-rockchip-naneng-combphy.c`.

use alloc::sync::Arc;
use core::time::Duration;

use super::{
    ResetLine,
    udphy::{config::UdphyGrfReg, regmap::Regmap},
};
use crate::{
    Mmio,
    err::{Result, USBError},
    osal::Kernel,
};

const REF_CLOCK_24MHZ: u64 = 24_000_000;
const REF_CLOCK_25MHZ: u64 = 25_000_000;
const REF_CLOCK_100MHZ: u64 = 100_000_000;

// RK3568/RK3576 Combo PHY MMIO registers
const RK3568_PHYREG6: u32 = 0x14;
const RK3568_PHYREG6_PLL_DIV_MASK: u32 = 0x3 << 6;
const RK3568_PHYREG6_PLL_DIV_2: u32 = 1 << 6;

const RK3568_PHYREG8: u32 = 0x1c;
const RK3568_PHYREG8_SSC_EN: u32 = 1 << 4;

const RK3568_PHYREG11: u32 = 0x28;
const RK3568_PHYREG11_SU_TRIM_0_7: u32 = 0xf0;

const RK3568_PHYREG12: u32 = 0x2c;
const RK3568_PHYREG12_PLL_LPF_ADJ_VALUE: u32 = 4;

const RK3568_PHYREG15: u32 = 0x38;
const RK3568_PHYREG15_CTLE_EN: u32 = 1 << 0;
const RK3568_PHYREG15_SSC_CNT_MASK: u32 = 0x3 << 6;
const RK3568_PHYREG15_SSC_CNT_VALUE: u32 = 1 << 6;

const RK3568_PHYREG16: u32 = 0x3c;
const RK3568_PHYREG16_SSC_CNT_VALUE: u32 = 0x5f;

const RK3568_PHYREG18: u32 = 0x44;
const RK3568_PHYREG18_PLL_LOOP: u32 = 0x32;

const RK3576_PHYREG21: u32 = 0x50;
const RK3576_PHYREG21_RX_SQUELCH_VAL: u32 = 0x0d;

const RK3568_PHYREG32: u32 = 0x7c;
const RK3568_PHYREG32_SSC_MASK: u32 = 0xf << 4;
const RK3568_PHYREG32_SSC_DOWNWARD: u32 = 1 << 4;

const RK3568_PHYREG33: u32 = 0x80;
const RK3568_PHYREG33_PLL_SSC_CTRL: u32 = 1 << 5;
const RK3568_PHYREG33_PLL_KVCO_MASK: u32 = 0x7 << 2;
const RK3576_PHYREG33_PLL_KVCO_USB3: u32 = 1 << 3;

// RK3576 pipe-phy-grf registers
const USB_MODE_SET: UdphyGrfReg = UdphyGrfReg {
    offset: 0x0000,
    bitend: 5,
    bitstart: 0,
    disable: 0x00,
    enable: 0x04,
};

const PIPE_CLK_24M: UdphyGrfReg = UdphyGrfReg {
    offset: 0x0004,
    bitend: 14,
    bitstart: 13,
    disable: 0x00,
    enable: 0x00,
};

const PIPE_CLK_25M: UdphyGrfReg = UdphyGrfReg {
    offset: 0x0004,
    bitend: 14,
    bitstart: 13,
    disable: 0x00,
    enable: 0x01,
};

const PIPE_CLK_100M: UdphyGrfReg = UdphyGrfReg {
    offset: 0x0004,
    bitend: 14,
    bitstart: 13,
    disable: 0x00,
    enable: 0x02,
};

const PIPE_TXELEC_SEL: UdphyGrfReg = UdphyGrfReg {
    offset: 0x0008,
    bitend: 12,
    bitstart: 12,
    disable: 0x00,
    enable: 0x01,
};

const PIPE_TXCOMP_SEL: UdphyGrfReg = UdphyGrfReg {
    offset: 0x0008,
    bitend: 15,
    bitstart: 15,
    disable: 0x00,
    enable: 0x01,
};

const PIPE_CLK_EXT: UdphyGrfReg = UdphyGrfReg {
    offset: 0x000c,
    bitend: 9,
    bitstart: 8,
    disable: 0x02,
    enable: 0x01,
};

const PIPE_PHY_STATUS: UdphyGrfReg = UdphyGrfReg {
    offset: 0x0034,
    bitend: 6,
    bitstart: 6,
    disable: 0x01,
    enable: 0x00,
};

pub struct NanengCombPhyParam {
    pub pipe_grf: Mmio,
    pub phy_grf: Mmio,
    pub apb_reset: Option<Arc<dyn ResetLine>>,
    pub reset: Arc<dyn ResetLine>,
    pub refclk_rate: u64,
    pub enable_ssc: bool,
    pub ext_refclk: bool,
}

pub(super) struct NanengCombPhy {
    mmio: Regmap,
    pipe_grf: Regmap,
    phy_grf: Regmap,
    apb_reset: Option<Arc<dyn ResetLine>>,
    reset: Arc<dyn ResetLine>,
    refclk_rate: u64,
    enable_ssc: bool,
    ext_refclk: bool,
}

impl NanengCombPhy {
    pub fn new(mmio: Mmio, param: NanengCombPhyParam) -> Self {
        Self {
            mmio: Regmap::new(mmio),
            pipe_grf: Regmap::new(param.pipe_grf),
            phy_grf: Regmap::new(param.phy_grf),
            apb_reset: param.apb_reset,
            reset: param.reset,
            refclk_rate: param.refclk_rate,
            enable_ssc: param.enable_ssc,
            ext_refclk: param.ext_refclk,
        }
    }

    fn updatel(&self, offset: u32, mask: u32, val: u32) {
        let temp = (self.mmio.reg_read(offset) & !mask) | (val & mask);
        self.mmio.reg_write(offset, temp);
    }

    fn is_ready(&self) -> bool {
        let mask = (1u32 << (PIPE_PHY_STATUS.bitend - PIPE_PHY_STATUS.bitstart + 1)) - 1;
        let val =
            (self.phy_grf.reg_read(PIPE_PHY_STATUS.offset) >> PIPE_PHY_STATUS.bitstart) & mask;
        val == PIPE_PHY_STATUS.enable
    }

    fn dump_registers(&self, stage: &str) {
        info!(
            "Naneng CombPHY [{stage}]: refclk={} Hz, enable_ssc={}, ext_refclk={}, apb_rst={}",
            self.refclk_rate,
            self.enable_ssc,
            self.ext_refclk,
            self.apb_reset.is_some()
        );
        info!(
            "  pipe_grf[0x38]={:#010x} | phy_grf: 0x00={:#010x} 0x04={:#010x} 0x08={:#010x} \
             0x0c={:#010x} 0x14={:#010x} 0x34={:#010x}",
            self.pipe_grf.reg_read(0x38),
            self.phy_grf.reg_read(0x00),
            self.phy_grf.reg_read(0x04),
            self.phy_grf.reg_read(0x08),
            self.phy_grf.reg_read(0x0c),
            self.phy_grf.reg_read(0x14),
            self.phy_grf.reg_read(0x34),
        );
        info!(
            "  mmio: reg6(0x14)={:#010x} reg8(0x1c)={:#010x} reg11(0x28)={:#010x} \
             reg12(0x2c)={:#010x} reg15(0x38)={:#010x} reg16(0x3c)={:#010x} reg18(0x44)={:#010x} \
             reg21(0x50)={:#010x} reg32(0x7c)={:#010x} reg33(0x80)={:#010x}",
            self.mmio.reg_read(RK3568_PHYREG6),
            self.mmio.reg_read(RK3568_PHYREG8),
            self.mmio.reg_read(RK3568_PHYREG11),
            self.mmio.reg_read(RK3568_PHYREG12),
            self.mmio.reg_read(RK3568_PHYREG15),
            self.mmio.reg_read(RK3568_PHYREG16),
            self.mmio.reg_read(RK3568_PHYREG18),
            self.mmio.reg_read(RK3576_PHYREG21),
            self.mmio.reg_read(RK3568_PHYREG32),
            self.mmio.reg_read(RK3568_PHYREG33),
        );
    }

    pub async fn setup(&mut self, kernel: &Kernel) -> Result<()> {
        // Ensure APB register bus is out of reset before touching CombPHY MMIO.
        if let Some(apb_reset) = &self.apb_reset {
            apb_reset.deassert();
        }
        self.reset.assert();
        self.dump_registers("before-cfg");

        // Enable adaptive CTLE for USB3.0 Rx
        self.updatel(
            RK3568_PHYREG15,
            RK3568_PHYREG15_CTLE_EN,
            RK3568_PHYREG15_CTLE_EN,
        );

        // Set PLL KVCO fine tuning signals
        self.updatel(
            RK3568_PHYREG33,
            RK3568_PHYREG33_PLL_KVCO_MASK,
            RK3576_PHYREG33_PLL_KVCO_USB3,
        );

        // Set PLL LPF R1 to su_trim[10:7]=1001
        self.mmio
            .reg_write(RK3568_PHYREG12, RK3568_PHYREG12_PLL_LPF_ADJ_VALUE);

        // Set PLL input clock divider 1/2
        self.updatel(
            RK3568_PHYREG6,
            RK3568_PHYREG6_PLL_DIV_MASK,
            RK3568_PHYREG6_PLL_DIV_2,
        );

        // Set PLL loop divider
        self.mmio
            .reg_write(RK3568_PHYREG18, RK3568_PHYREG18_PLL_LOOP);

        // Set PLL KVCO to min and set PLL charge pump current to max
        self.mmio
            .reg_write(RK3568_PHYREG11, RK3568_PHYREG11_SU_TRIM_0_7);

        // Set Rx squelch input filter bandwidth
        self.mmio
            .reg_write(RK3576_PHYREG21, RK3576_PHYREG21_RX_SQUELCH_VAL);

        self.phy_grf.grfreg_write(&PIPE_TXCOMP_SEL, false);
        self.phy_grf.grfreg_write(&PIPE_TXELEC_SEL, false);
        self.phy_grf.grfreg_write(&USB_MODE_SET, true);

        match self.refclk_rate {
            REF_CLOCK_24MHZ => {
                self.phy_grf.grfreg_write(&PIPE_CLK_24M, true);
                // Set ssc_cnt[9:0]=0101111101 & 31.5KHz
                self.updatel(
                    RK3568_PHYREG15,
                    RK3568_PHYREG15_SSC_CNT_MASK,
                    RK3568_PHYREG15_SSC_CNT_VALUE,
                );
                self.mmio
                    .reg_write(RK3568_PHYREG16, RK3568_PHYREG16_SSC_CNT_VALUE);
            }
            REF_CLOCK_25MHZ => {
                self.phy_grf.grfreg_write(&PIPE_CLK_25M, true);
            }
            REF_CLOCK_100MHZ => {
                self.phy_grf.grfreg_write(&PIPE_CLK_100M, true);
            }
            rate => {
                return Err(USBError::Other(anyhow!(
                    "Naneng CombPHY: unsupported refclk rate {rate} Hz"
                )));
            }
        }

        if self.ext_refclk {
            self.phy_grf.grfreg_write(&PIPE_CLK_EXT, true);
        }

        // Set SSC downward spread spectrum for USB3
        self.updatel(
            RK3568_PHYREG32,
            RK3568_PHYREG32_SSC_MASK,
            RK3568_PHYREG32_SSC_DOWNWARD,
        );

        if self.enable_ssc {
            self.updatel(RK3568_PHYREG8, RK3568_PHYREG8_SSC_EN, RK3568_PHYREG8_SSC_EN);
            self.updatel(
                RK3568_PHYREG33,
                RK3568_PHYREG33_PLL_SSC_CTRL,
                RK3568_PHYREG33_PLL_SSC_CTRL,
            );
        }

        self.reset.deassert();

        let mut ready = false;
        for _ in 0..100 {
            if self.is_ready() {
                ready = true;
                break;
            }
            kernel.delay(Duration::from_micros(10));
        }
        if !ready {
            warn!(
                "Naneng CombPHY: wait phy status ready timeout (phy_grf[0x34]={:#010x}, bit6={})",
                self.phy_grf.reg_read(PIPE_PHY_STATUS.offset),
                (self.phy_grf.reg_read(PIPE_PHY_STATUS.offset) >> PIPE_PHY_STATUS.bitstart) & 1
            );
            self.dump_registers("timeout");
        } else {
            info!(
                "DWC3: RK3576 Naneng CombPHY USB3 ready (refclk={} Hz)",
                self.refclk_rate
            );
            self.dump_registers("ready");
        }

        Ok(())
    }
}
