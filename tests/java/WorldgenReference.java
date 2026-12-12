import net.minecraft.world.level.levelgen.WorldgenRandom;
import net.minecraft.world.level.levelgen.XoroshiroRandomSource;

public class WorldgenReference {
    public static void main(String[] a) {
        long[] seeds = {0L, 12345L, -1L, -4009611042014201934L};
        int[][] pos = {{0,0},{16,16},{-32,48},{1632,1088}};
        for (long s : seeds) for (int[] p : pos) {
            WorldgenRandom r = new WorldgenRandom(new XoroshiroRandomSource(0L));
            long d = r.setDecorationSeed(s, p[0], p[1]);
            float f1 = r.nextFloat(), f2 = r.nextFloat();
            WorldgenRandom r2 = new WorldgenRandom(new XoroshiroRandomSource(0L));
            long d2 = r2.setDecorationSeed(s, p[0], p[1]);
            r2.setFeatureSeed(d2, 19, 4);
            float g1 = r2.nextFloat(), g2 = r2.nextFloat();
            System.out.println(s + " " + p[0] + " " + p[1] + " " + d + " " + f1 + " " + f2 + " " + g1 + " " + g2);
        }
    }
}
