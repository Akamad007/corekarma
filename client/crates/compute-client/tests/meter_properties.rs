use compute_protocol::{
    domain::{Quote, Resources},
    usage::{GpuUsage, cpu_settlement, price},
};
use proptest::prelude::*;

#[test]
fn gpu_busy_idle_and_missing_intervals_have_distinct_billing_semantics() {
    let mut usage = GpuUsage::default();
    let rate = 120;
    usage.add(4_000_000, Some(75)).unwrap();
    assert_eq!(usage.active_pct_us, 300_000_000);
    assert_eq!(price(0, usage.active_pct_us, 0, rate).unwrap(), 360);

    usage.add(2_000_000, Some(0)).unwrap();
    assert_eq!(usage.covered_us, 6_000_000);
    assert_eq!(usage.allocated_us, 6_000_000);

    usage.add(3_000_000, None).unwrap();
    assert_eq!(usage.allocated_us, 9_000_000);
    assert_eq!(usage.covered_us, 6_000_000);
    assert_eq!(usage.active_pct_us, 300_000_000);
    assert_eq!(price(0, usage.active_pct_us, 0, rate).unwrap(), 360);

    assert!(usage.add(1, Some(101)).is_err());
    assert!(usage.add(0, None).is_err());
    assert_eq!(usage.allocated_us, 9_000_000);
}
proptest! {
    #[test]
    fn cpu_carry_preserves_value_across_rates_without_exceeding_reservations(
        cpu_millis in 100u32..=16_000,
        attempts in prop::collection::vec((1u32..=1800, 0i64..=1_000_000, 0i64..=1_000_000), 1..24),
    ) {
        let resource = Resources { cpu_millis, ram_mib: 512, scratch_mib: 32, gpus: 0 };
        let mut carry = 0;
        let mut charged = 0i128;
        let mut measured_value = 0i128;
        for (timeout, rate, fraction) in attempts {
            let quote = Quote {
                hardware_class: None, gpu_board: None, gpu_overflow: None,
                asset: "contribution".into(), meter: "cpu-v2".into(),
                cpu_rate: rate, gpu_rate: 0, budget: i64::MAX,
            };
            let maximum_cpu_us = (i64::from(timeout) + 2) * i64::from(cpu_millis) * 1000;
            let measured_us = maximum_cpu_us * fraction / 1_000_000;
            let (amount, remainder) = cpu_settlement(&resource, &quote, measured_us, carry).unwrap();
            prop_assert!(amount <= quote.attempt_maximum(&resource, timeout).unwrap().total);
            carry = remainder;
            charged += i128::from(amount);
            measured_value += i128::from(measured_us) * i128::from(rate);
        }
        prop_assert_eq!(charged * 1_000_000 + i128::from(carry), measured_value);
    }

 #[test]
 fn settlement_retains_fraction_until_the_end(us in 0i64..1_000_000_000,rate in 0i64..100_000,pct in 0u32..=100,gpu_rate in 0i64..10_000){
 let n=i128::from(us)*i128::from(rate)*100+i128::from(us)*i128::from(pct)*i128::from(gpu_rate);
 let charge=price(us,i128::from(us)*i128::from(pct),rate,gpu_rate).unwrap();
 prop_assert!(i128::from(charge)*100_000_000<=n && n<(i128::from(charge)+1)*100_000_000);
 }
 #[test]
 fn unknown_coverage_never_becomes_activity(intervals in prop::collection::vec((1i64..1_000_000,prop::option::of(0u32..=100)),1..64)){
 let mut m=GpuUsage::default();let mut unknown=0i64;for (us,p) in intervals {m.add(us,p).unwrap();if p.is_none(){unknown+=us}}
 prop_assert_eq!(m.allocated_us-m.covered_us,unknown);prop_assert!(m.active_pct_us<=100*i128::from(m.covered_us));
 }
}
