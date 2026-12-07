fn energy(x: &[f64], y: &[f64], z: &[f64], vx: &[f64], vy: &[f64], vz: &[f64], m: &[f64]) -> f64 {
    let mut e = 0.0;
    for i in 0..5 {
        e += 0.5 * m[i] * (vx[i] * vx[i] + vy[i] * vy[i] + vz[i] * vz[i]);
        for j in i + 1..5 {
            let dx = x[i] - x[j];
            let dy = y[i] - y[j];
            let dz = z[i] - z[j];
            e -= m[i] * m[j] / (dx * dx + dy * dy + dz * dz).sqrt();
        }
    }
    e
}

fn main() {
    let mut x: Vec<f64> = vec![0.0, 4.84, 8.34, 12.89, 15.37];
    let mut y = vec![0.0, -1.16, 4.12, -15.11, -25.9];
    let mut z = vec![0.0, -0.10, -0.4, -0.22, 0.17];
    let mut vx = vec![0.0, 0.606, -1.01, 1.08, 0.979];
    let mut vy = vec![0.0, 2.81, 1.82, 0.868, 0.594];
    let mut vz = vec![0.0, -0.02, 0.008, -0.01, -0.034];
    let m = vec![39.47, 0.037, 0.011, 0.0017, 0.002];
    let dt: f64 = 0.01;
    for _ in 0..1000000 {
        for i in 0..5 {
            for j in i + 1..5 {
                let dx = x[i] - x[j];
                let dy = y[i] - y[j];
                let dz = z[i] - z[j];
                let d2 = dx * dx + dy * dy + dz * dz;
                let mag = dt / (d2 * d2.sqrt());
                vx[i] -= dx * m[j] * mag;
                vy[i] -= dy * m[j] * mag;
                vz[i] -= dz * m[j] * mag;
                vx[j] += dx * m[i] * mag;
                vy[j] += dy * m[i] * mag;
                vz[j] += dz * m[i] * mag;
            }
        }
        for i in 0..5 {
            x[i] += dt * vx[i];
            y[i] += dt * vy[i];
            z[i] += dt * vz[i];
        }
    }
    println!("{}", (energy(&x, &y, &z, &vx, &vy, &vz, &m) * 1000000.0) as i64);
}
