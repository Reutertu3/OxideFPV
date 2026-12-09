# Converts rtw8812a_table.c (GPL-2.0 OR BSD-3-Clause) to Rust; used under BSD-3-Clause.
# Usage: python3 gen_tables.py LINUX/drivers/net/wireless/realtek/rtw88/rtw8812a_table.c tables.rs
import re, sys
src = open(sys.argv[1]).read()
consts = {"RTW_PWR_CUT_ALL_MSK": 0xFF, "RTW_PWR_INTF_ALL_MSK": 0xF, "RTW_PWR_INTF_USB_MSK": 2,
          "RTW_PWR_INTF_PCI_MSK": 4, "RTW_PWR_INTF_SDIO_MSK": 1, "RTW_PWR_ADDR_MAC": 0, "RTW_PWR_ADDR_USB": 1,
          "RTW_PWR_ADDR_PCIE": 2, "RTW_PWR_ADDR_SDIO": 3, "RTW_PWR_CMD_READ": 0, "RTW_PWR_CMD_WRITE": 1,
          "RTW_PWR_CMD_POLLING": 2, "RTW_PWR_CMD_DELAY": 3, "RTW_PWR_CMD_END": 4, "RTW_PWR_DELAY_US": 0,
          "RTW_PWR_DELAY_MS": 1}
def ev(t):
    t = re.sub(r"BIT\((\d+)\)", r"(1<<\1)", t.strip())
    return eval(t, {}, consts)
out = ["// Generated from rtw88/rtw8812a_table.c of Linux by gen_tables.py; do not edit.",
       "// Copyright(c) 2024 Realtek Corporation. Used under the BSD-3-Clause license: see LICENSE-BSD.",
for name in ["mac", "agc", "agc_diff_lb", "agc_diff_hb", "bb", "rf_a", "rf_b"]:
    body = re.search(r"static const u32 rtw8812a_%s\[\] = \{(.*?)\};" % name, src, re.S).group(1)
    nums = re.findall(r"0x[0-9a-fA-F]+", body)
    assert len(nums) % 2 == 0
    pairs = [(int(nums[i], 16), int(nums[i + 1], 16)) for i in range(0, len(nums), 2)]
    out.append(f"pub const {name.upper()}: &[(u32, u32)] = &[")
    out += [f"    ({a:#x}, {b:#x})," for a, b in pairs]
    out.append("];\n")
out.append("/// The USB steps of the power on flow: (offset, poll, mask, value). Not poll: write the bits.")
out.append("pub const POWER_ON: &[(u16, bool, u8, u8)] = &[")
for name in ["trans_carddis_to_cardemu_8812a", "trans_cardemu_to_act_8812a"]:
    body = re.search(r"static const struct rtw_pwr_seq_cmd %s\[\] = \{(.*?)\n\};" % name, src, re.S).group(1)
    for e in re.findall(r"\{([^{}]*)\}", body):
        f = [ev(x) for x in e.split(",")]
        off, cut, intf, base, cmd, mask, val = f
        if cmd == 4 or not intf & 2: continue
        assert base == 0 and cut == 0xff and cmd in (1, 2), e
        out.append(f"    ({off:#06x}, {'true' if cmd == 2 else 'false'}, {mask:#04x}, {val:#04x}),")
out.append("];")
open(sys.argv[2], "w").write("\n".join(out) + "\n")
