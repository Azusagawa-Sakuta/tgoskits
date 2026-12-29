extern crate alloc;

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::ptr::NonNull;

use crab_usb::{
    DwcNewParams, DwcParams, DwcPhy, NamedResetLine, NanengCombPhyParam, UdphyParam, Usb2PhyParam,
    Usb2PhyPortId, UsbPhyInterfaceMode,
    usb_if::{DrMode, Speed},
};
use fdt_edit::{Fdt, Node, NodeType, Phandle, RegFixed};
use log::{debug, info, warn};
use rdrive::{
    probe::{
        OnProbeError,
        fdt::{
            ClockLine, ResetLine as RdriveResetLine, apply_assigned_clocks, clock_lines,
            reset_lines,
        },
    },
    register::{FdtInfo, ProbeFdt},
};

use super::{ProbeFdtUsbHost, usb_device_dma, usb_runtime};
use crate::mmio::iomap;

const DRIVER_NAME: &str = "usb-dwc-xhci";

crate::model_register!(
    name: "USB DWC xHCI",
    level: ProbeLevel::PostKernel,
    priority: ProbePriority::DEFAULT,
    probe_kinds: &[
        ProbeKind::Fdt {
            compatibles: &["snps,dwc3"],
            on_probe: probe
        }
    ],
);

struct UsbResetLine(RdriveResetLine);

impl crab_usb::ResetLine for UsbResetLine {
    fn assert(&self) {
        if let Err(err) = self.0.assert() {
            warn!(
                "failed to assert RK3588 reset {:?} ({:#x}): {err}",
                self.0.name(),
                self.0.id().raw()
            );
        }
    }

    fn deassert(&self) {
        if let Err(err) = self.0.deassert() {
            warn!(
                "failed to deassert RK3588 reset {:?} ({:#x}): {err}",
                self.0.name(),
                self.0.id().raw()
            );
        }
    }
}

struct Usb2PhyResources {
    port_name: String,
    reg: usize,
    grf: Phandle,
    resets: Vec<NamedResetLine>,
    clocks: Vec<ClockLine>,
}

struct UsbdpPhyResources {
    id: usize,
    reg: RegFixed,
    u2phy_grf: Phandle,
    usb_grf: Phandle,
    usbdpphy_grf: Phandle,
    vo_grf: Phandle,
    dp_lane_mux: Vec<u32>,
    resets: Vec<NamedResetLine>,
    clocks: Vec<ClockLine>,
}

struct NanengCombPhyResources {
    reg: RegFixed,
    pipe_grf: Phandle,
    phy_grf: Phandle,
    apb_reset: Option<NamedResetLine>,
    reset: NamedResetLine,
    ref_clock: ClockLine,
    enable_ssc: bool,
    ext_refclk: bool,
    clocks: Vec<ClockLine>,
}

enum HostPhyResources {
    Usbdp(UsbdpPhyResources),
    NanengCombPhy(NanengCombPhyResources),
}

struct DwcResources {
    ctrl: RegFixed,
    clocks: Vec<ClockLine>,
    ctrl_resets: Vec<NamedResetLine>,
    usb2: Usb2PhyResources,
    phy: HostPhyResources,
    params: DwcParams,
}

fn probe(probe: ProbeFdt<'_>) -> Result<(), OnProbeError> {
    let info = probe.info();
    let dma = usb_device_dma(crate::binding_resolver::dma_coherency_from_fdt(info));
    match prop_str(info.node.as_node(), "dr_mode") {
        // Starry does not expose a USB gadget/role-switch backend. On boards
        // where firmware describes the physically host-facing port as OTG,
        // keep the controller in its host role so usbfs can enumerate devices.
        Some("host" | "otg") => {}
        Some(mode) => {
            debug!("skip DWC3 node {} because dr_mode={mode}", info.node.name());
            return Err(OnProbeError::NotMatch);
        }
        None => {
            debug!(
                "skip DWC3 node {} because dr_mode is missing",
                info.node.name()
            );
            return Err(OnProbeError::NotMatch);
        }
    }

    let fdt = live_fdt()?;
    let resources = collect_resources(info, fdt)?;

    enable_clocks(&resources.clocks)?;

    let ctrl = map_reg(resources.ctrl)?;
    let phy = match &resources.phy {
        HostPhyResources::Usbdp(dp) => DwcPhy::Usbdp(
            map_reg(dp.reg)?,
            UdphyParam {
                id: dp.id,
                u2phy_grf: map_phandle_reg(fdt, dp.u2phy_grf, "rockchip,u2phy-grf")?,
                usb_grf: map_phandle_reg(fdt, dp.usb_grf, "rockchip,usb-grf")?,
                usbdpphy_grf: map_phandle_reg(fdt, dp.usbdpphy_grf, "rockchip,usbdpphy-grf")?,
                vo_grf: map_phandle_reg(fdt, dp.vo_grf, "rockchip,vo-grf")?,
                dp_lane_mux: &dp.dp_lane_mux,
                rst_list: &dp.resets,
            },
        ),
        HostPhyResources::NanengCombPhy(comb) => {
            let refclk_rate = comb.ref_clock.rate()?;
            DwcPhy::NanengCombPhy(
                map_reg(comb.reg)?,
                NanengCombPhyParam {
                    pipe_grf: map_phandle_reg(fdt, comb.pipe_grf, "rockchip,pipe-grf")?,
                    phy_grf: map_phandle_reg(fdt, comb.phy_grf, "rockchip,pipe-phy-grf")?,
                    apb_reset: comb.apb_reset.as_ref().map(NamedResetLine::line),
                    reset: comb.reset.line(),
                    refclk_rate,
                    enable_ssc: comb.enable_ssc,
                    ext_refclk: comb.ext_refclk,
                },
            )
        }
    };
    let usb2phy_grf = map_phandle_reg(fdt, resources.usb2.grf, "usb2phy-grf")?;

    let usb2_port = Usb2PhyPortId::from_node_name(&resources.usb2.port_name).ok_or_else(|| {
        OnProbeError::other(format!(
            "unsupported USB2 PHY port name {}",
            resources.usb2.port_name
        ))
    })?;

    let host = crab_usb::USBHost::new_dwc(DwcNewParams {
        ctrl,
        phy,
        usb2_phy_param: Usb2PhyParam {
            reg: resources.usb2.reg,
            port_kind: usb2_port,
            usb_grf: usb2phy_grf,
            rst_list: &resources.usb2.resets,
        },
        rst_list: &resources.ctrl_resets,
        params: resources.params,
        dma,
        kernel: usb_runtime(),
    })
    .map_err(|err| {
        OnProbeError::other(format!(
            "failed to create DWC xHCI host for [{}]: {err}",
            info.node.name()
        ))
    })?;

    let node_name = probe.info().node.name().to_string();
    let irq = probe.register_usb_host(DRIVER_NAME, host)?;
    info!(
        "DWC xHCI driver initialized successfully for {} with irq {:?}",
        node_name, irq
    );
    Ok(())
}

fn collect_resources(info: &FdtInfo<'_>, fdt: &Fdt) -> Result<DwcResources, OnProbeError> {
    let ctrl = info
        .node
        .regs()
        .into_iter()
        .next()
        .ok_or_else(|| OnProbeError::other(format!("[{}] has no reg", info.node.name())))?;
    let (usb2_port, usbdp_port) = parse_phys(info.node.as_node())?;
    let usb2 = collect_usb2_phy(fdt, usb2_port)?;

    let mut clocks = Vec::new();
    if let Some(parent) = info.node.parent() {
        apply_assigned_clocks(parent)?;
        clocks.extend(clock_lines(parent)?);
    }
    clocks.extend(info.clock_lines()?);
    clocks.extend(usb2.clocks.iter().cloned());
    let phy = if is_naneng_combphy(fdt, usbdp_port) {
        let comb = collect_naneng_combphy(info.node.as_node(), fdt, usbdp_port)?;
        clocks.extend(comb.clocks.iter().cloned());
        HostPhyResources::NanengCombPhy(comb)
    } else {
        let dp = collect_usbdp_phy(fdt, usbdp_port)?;
        clocks.extend(dp.clocks.iter().cloned());
        HostPhyResources::Usbdp(dp)
    };

    Ok(DwcResources {
        ctrl,
        clocks,
        ctrl_resets: parse_resets(info.node)?,
        usb2,
        phy,
        params: parse_dwc_params(info.node.as_node()),
    })
}

fn is_naneng_combphy(fdt: &Fdt, phandle: Phandle) -> bool {
    fdt.get_by_phandle(phandle).is_some_and(|node| {
        node.as_node()
            .compatibles()
            .any(|c| c == "rockchip,rk3576-naneng-combphy")
    })
}

fn collect_naneng_combphy(
    node: &Node,
    fdt: &Fdt,
    combo: Phandle,
) -> Result<NanengCombPhyResources, OnProbeError> {
    let phy = fdt
        .get_by_phandle(combo)
        .ok_or_else(|| OnProbeError::other("missing combo PHY"))?;
    let usb_mode = node
        .get_property("phys")
        .is_some_and(|p| p.get_u32_iter().skip(2).eq([4]));
    if !usb_mode {
        return Err(OnProbeError::other(format!(
            "[{}] combo PHY is not configured for PHY_TYPE_USB3",
            node.name()
        )));
    }
    let reg = phy
        .regs()
        .into_iter()
        .next()
        .ok_or_else(|| OnProbeError::other(format!("[{}] has no reg", phy.name())))?;
    let pipe_grf = required_phandle_prop(phy.as_node(), "rockchip,pipe-grf", phy.name())?;
    let phy_grf = required_phandle_prop(phy.as_node(), "rockchip,pipe-phy-grf", phy.name())?;
    let resets = parse_resets(phy)?;
    let apb_reset = resets
        .iter()
        .find(|rst| matches!(rst.name(), "combphy-apb" | "apb"))
        .cloned();
    let reset = resets
        .iter()
        .find(|rst| rst.name() == "phy")
        .or_else(|| resets.iter().find(|rst| rst.name() == "combphy"))
        .or_else(|| resets.first())
        .cloned()
        .ok_or_else(|| {
            OnProbeError::other(format!("[{}] missing phy/combphy reset", phy.name()))
        })?;

    apply_assigned_clocks(phy)?;
    let clocks = clock_lines(phy)?;
    let ref_clock = clocks
        .iter()
        .find(|clk| clk.name().is_some_and(|name| name.starts_with("ref")))
        .cloned()
        .ok_or_else(|| OnProbeError::other(format!("[{}] missing ref clock", phy.name())))?;

    Ok(NanengCombPhyResources {
        reg,
        pipe_grf,
        phy_grf,
        apb_reset,
        reset,
        ref_clock,
        enable_ssc: has_prop(phy.as_node(), &["rockchip,enable-ssc"]),
        ext_refclk: has_prop(phy.as_node(), &["rockchip,ext-refclk"]),
        clocks,
    })
}

fn collect_usb2_phy(fdt: &Fdt, port_phandle: Phandle) -> Result<Usb2PhyResources, OnProbeError> {
    let port = fdt
        .get_by_phandle(port_phandle)
        .ok_or_else(|| OnProbeError::other(format!("USB2 PHY port {port_phandle:?} not found")))?;
    let phy = port.parent().ok_or_else(|| {
        OnProbeError::other(format!("[{}] has no USB2 PHY parent node", port.name()))
    })?;
    let grf = phy
        .parent()
        .and_then(|node| node.as_node().phandle())
        .ok_or_else(|| {
            OnProbeError::other(format!("[{}] has no USB2 PHY GRF parent", phy.name()))
        })?;
    let phy_reg = phy
        .regs()
        .into_iter()
        .next()
        .ok_or_else(|| OnProbeError::other(format!("[{}] has no reg", phy.name())))?;
    let reg = phy_reg.child_bus_address as usize;

    Ok(Usb2PhyResources {
        port_name: port.name().to_string(),
        reg,
        grf,
        resets: parse_resets(phy)?,
        clocks: {
            apply_assigned_clocks(phy)?;
            clock_lines(phy)?
        },
    })
}

fn collect_usbdp_phy(fdt: &Fdt, port_phandle: Phandle) -> Result<UsbdpPhyResources, OnProbeError> {
    let port = fdt
        .get_by_phandle(port_phandle)
        .ok_or_else(|| OnProbeError::other(format!("USBDP PHY port {port_phandle:?} not found")))?;
    let phy = port.parent().ok_or_else(|| {
        OnProbeError::other(format!("[{}] has no USBDP PHY parent node", port.name()))
    })?;
    let reg = phy
        .regs()
        .into_iter()
        .next()
        .ok_or_else(|| OnProbeError::other(format!("[{}] has no reg", phy.name())))?;

    Ok(UsbdpPhyResources {
        id: usbdp_phy_id(fdt, phy)?,
        reg,
        u2phy_grf: required_phandle_prop(phy.as_node(), "rockchip,u2phy-grf", phy.name())?,
        usb_grf: required_phandle_prop(phy.as_node(), "rockchip,usb-grf", phy.name())?,
        usbdpphy_grf: required_phandle_prop(phy.as_node(), "rockchip,usbdpphy-grf", phy.name())?,
        vo_grf: required_phandle_prop(phy.as_node(), "rockchip,vo-grf", phy.name())?,
        dp_lane_mux: phy
            .as_node()
            .get_property("rockchip,dp-lane-mux")
            .map(|prop| prop.get_u32_iter().collect())
            .unwrap_or_default(),
        resets: parse_resets(phy)?,
        clocks: {
            apply_assigned_clocks(phy)?;
            clock_lines(phy)?
        },
    })
}

fn parse_phys(node: &Node) -> Result<(Phandle, Phandle), OnProbeError> {
    let phys = node
        .get_property("phys")
        .ok_or_else(|| OnProbeError::other(format!("[{}] has no phys", node.name())))?
        .get_u32_iter()
        .map(Phandle::from)
        .collect::<Vec<_>>();
    if phys.len() < 2 {
        return Err(OnProbeError::other(format!(
            "[{}] needs both USB2 and USB3 PHY phandles",
            node.name()
        )));
    }
    Ok((phys[0], phys[1]))
}

fn parse_resets(node: NodeType<'_>) -> Result<Vec<NamedResetLine>, OnProbeError> {
    reset_lines(node)?
        .into_iter()
        .map(|reset| {
            let name = reset.name().ok_or_else(|| {
                OnProbeError::other(format!("[{}] has reset without reset-names", node.name()))
            })?;
            Ok(NamedResetLine::new(name.to_string(), UsbResetLine(reset)))
        })
        .collect()
}

fn parse_dwc_params(node: &Node) -> DwcParams {
    let mut params = DwcParams {
        dr_mode: DrMode::Host,
        max_speed: match prop_str(node, "maximum-speed") {
            Some("super-speed-plus") => Speed::SuperSpeedPlus,
            Some("super-speed") => Speed::SuperSpeed,
            Some("high-speed") => Speed::High,
            Some("full-speed") => Speed::Full,
            Some("low-speed") => Speed::Low,
            _ => Speed::SuperSpeed,
        },
        ..DwcParams::default()
    };

    match prop_str(node, "phy_type") {
        Some("utmi") => params.hsphy_mode = UsbPhyInterfaceMode::Utmi,
        Some("utmi_wide") => params.hsphy_mode = UsbPhyInterfaceMode::UtmiWide,
        _ => {}
    }

    params.has_lpm_erratum = has_prop(node, &["snps,has-lpm-erratum"]);
    params.is_utmi_l1_suspend = has_prop(node, &["snps,is-utmi-l1-suspend"]);
    params.disable_scramble_quirk = has_prop(
        node,
        &["snps,disable_scramble_quirk", "snps,disable-scramble-quirk"],
    );
    params.u2exit_lfps_quirk =
        has_prop(node, &["snps,u2exit_lfps_quirk", "snps,u2exit-lfps-quirk"]);
    params.u2ss_inp3_quirk = has_prop(node, &["snps,u2ss_inp3_quirk", "snps,u2ss-inp3-quirk"]);
    params.req_p1p2p3_quirk = has_prop(node, &["snps,req_p1p2p3_quirk", "snps,req-p1p2p3-quirk"]);
    params.del_p1p2p3_quirk = has_prop(node, &["snps,del_p1p2p3_quirk", "snps,del-p1p2p3-quirk"]);
    params.del_phy_power_chg_quirk = has_prop(
        node,
        &[
            "snps,del_phy_power_chg_quirk",
            "snps,del-phy-power-chg-quirk",
        ],
    );
    params.dis_del_phy_power_chg_quirk = has_prop(
        node,
        &[
            "snps,dis_del_phy_power_chg_quirk",
            "snps,dis-del-phy-power-chg-quirk",
        ],
    );
    params.dis_rxdet_inp3_quirk = has_prop(
        node,
        &["snps,dis_rxdet_inp3_quirk", "snps,dis-rxdet-inp3-quirk"],
    );
    params.dis_tx_ipgap_linecheck_quirk = has_prop(
        node,
        &[
            "snps,dis_tx_ipgap_linecheck_quirk",
            "snps,dis-tx-ipgap-linecheck-quirk",
        ],
    );
    params.parkmode_disable_hs_quirk = has_prop(
        node,
        &[
            "snps,parkmode_disable_hs_quirk",
            "snps,parkmode-disable-hs-quirk",
        ],
    );
    params.parkmode_disable_ss_quirk = has_prop(
        node,
        &[
            "snps,parkmode_disable_ss_quirk",
            "snps,parkmode-disable-ss-quirk",
        ],
    );
    params.lfps_filter_quirk =
        has_prop(node, &["snps,lfps_filter_quirk", "snps,lfps-filter-quirk"]);
    params.rx_detect_poll_quirk = has_prop(
        node,
        &["snps,rx_detect_poll_quirk", "snps,rx-detect-poll-quirk"],
    );
    params.dis_u3_susphy_quirk = has_prop(
        node,
        &["snps,dis_u3_susphy_quirk", "snps,dis-u3-susphy-quirk"],
    );
    params.dis_u2_susphy_quirk = has_prop(
        node,
        &["snps,dis_u2_susphy_quirk", "snps,dis-u2-susphy-quirk"],
    );
    params.dis_u1u2_quirk = has_prop(
        node,
        &[
            "snps,dis_u1u2_quirk",
            "snps,dis-u1-entry-quirk",
            "snps,dis-u2-entry-quirk",
        ],
    );
    params.dis_enblslpm_quirk = has_prop(
        node,
        &["snps,dis_enblslpm_quirk", "snps,dis-enblslpm-quirk"],
    );
    params.dis_u2_freeclk_exists_quirk = has_prop(
        node,
        &[
            "snps,dis-u2-freeclk-exists-quirk",
            "snps,dis_u2_freeclk_exists_quirk",
        ],
    );
    params.tx_de_emphasis_quirk = has_prop(
        node,
        &["snps,tx_de_emphasis_quirk", "snps,tx-de-emphasis-quirk"],
    );

    params
}

fn enable_clocks(clocks: &[ClockLine]) -> Result<(), OnProbeError> {
    for clock in clocks {
        let id = clock.id().raw();
        if id == 0 {
            continue;
        }

        clock.enable()?;
        debug!("DWC xHCI clock {:?} ({id:#x}) enabled", clock.name());
    }
    Ok(())
}

fn usbdp_phy_id(fdt: &Fdt, phy: NodeType<'_>) -> Result<usize, OnProbeError> {
    let phy_path = phy.path();
    if let Some(aliases) = fdt.all_nodes().find(|node| node.name() == "aliases") {
        for prop in aliases.as_node().properties() {
            let Some(suffix) = prop.name().strip_prefix("usbdp") else {
                continue;
            };
            let Ok(id) = suffix.parse::<usize>() else {
                continue;
            };
            if prop.as_str() == Some(phy_path.as_str()) {
                return Ok(id);
            }
        }
    }

    if phy.name().contains("fed80000") {
        return Ok(0);
    }
    if phy.name().contains("fed90000") {
        return Ok(1);
    }
    if phy.name().contains("2b010000") {
        return Ok(0);
    }
    Err(OnProbeError::other(format!(
        "failed to resolve USBDP PHY id for {}",
        phy.path()
    )))
}

fn required_phandle_prop(node: &Node, name: &str, context: &str) -> Result<Phandle, OnProbeError> {
    get_phandle_prop(node, name)
        .ok_or_else(|| OnProbeError::other(format!("[{context}] has no {name}")))
}

fn get_phandle_prop(node: &Node, name: &str) -> Option<Phandle> {
    node.get_property(name)
        .and_then(|prop| prop.get_u32())
        .map(Phandle::from)
}

fn prop_str<'a>(node: &'a Node, name: &str) -> Option<&'a str> {
    node.get_property(name).and_then(|prop| prop.as_str())
}

fn has_prop(node: &Node, names: &[&str]) -> bool {
    names.iter().any(|name| node.get_property(name).is_some())
}

fn live_fdt() -> Result<&'static Fdt, OnProbeError> {
    rdrive::fdt_ref().ok_or_else(|| OnProbeError::other("live FDT not found"))
}

fn map_phandle_reg(
    fdt: &Fdt,
    phandle: Phandle,
    context: &str,
) -> Result<NonNull<u8>, OnProbeError> {
    let node = fdt
        .get_by_phandle(phandle)
        .ok_or_else(|| OnProbeError::other(format!("{context} phandle {phandle:?} not found")))?;
    let reg = node.regs().into_iter().next().ok_or_else(|| {
        OnProbeError::other(format!("[{}] has no reg for {context}", node.name()))
    })?;
    map_reg(reg)
}

fn map_reg(reg: RegFixed) -> Result<NonNull<u8>, OnProbeError> {
    let size = align_up_4k((reg.size.unwrap_or(0x1000) as usize).max(1));
    iomap(reg.address as usize, size)
}

fn align_up_4k(size: usize) -> usize {
    const MASK: usize = 0xfff;
    (size + MASK) & !MASK
}
