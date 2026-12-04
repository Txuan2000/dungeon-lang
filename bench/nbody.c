#include <stdio.h>
#include <math.h>
#include <stdint.h>
static double energy(double* x, double* y, double* z, double* vx, double* vy, double* vz, double* m) {
    double e = 0.0;
    for (int i = 0; i < 5; i++) {
        e += 0.5 * m[i] * (vx[i] * vx[i] + vy[i] * vy[i] + vz[i] * vz[i]);
        for (int j = i + 1; j < 5; j++) {
            double dx = x[i] - x[j], dy = y[i] - y[j], dz = z[i] - z[j];
            e -= m[i] * m[j] / sqrt(dx * dx + dy * dy + dz * dz);
        }
    }
    return e;
}
int main(void) {
    double x[] = {0.0, 4.84, 8.34, 12.89, 15.37}, y[] = {0.0, -1.16, 4.12, -15.11, -25.9};
    double z[] = {0.0, -0.10, -0.4, -0.22, 0.17}, vx[] = {0.0, 0.606, -1.01, 1.08, 0.979};
    double vy[] = {0.0, 2.81, 1.82, 0.868, 0.594}, vz[] = {0.0, -0.02, 0.008, -0.01, -0.034};
    double m[] = {39.47, 0.037, 0.011, 0.0017, 0.002};
    double dt = 0.01;
    for (int step = 0; step < 1000000; step++) {
        for (int i = 0; i < 5; i++)
            for (int j = i + 1; j < 5; j++) {
                double dx = x[i] - x[j], dy = y[i] - y[j], dz = z[i] - z[j];
                double d2 = dx * dx + dy * dy + dz * dz;
                double mag = dt / (d2 * sqrt(d2));
                vx[i] -= dx * m[j] * mag; vy[i] -= dy * m[j] * mag; vz[i] -= dz * m[j] * mag;
                vx[j] += dx * m[i] * mag; vy[j] += dy * m[i] * mag; vz[j] += dz * m[i] * mag;
            }
        for (int i = 0; i < 5; i++) { x[i] += dt * vx[i]; y[i] += dt * vy[i]; z[i] += dt * vz[i]; }
    }
    printf("%lld\n", (long long)(energy(x, y, z, vx, vy, vz, m) * 1000000.0));
    return 0;
}
