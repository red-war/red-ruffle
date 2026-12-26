package {
    import flash.display.Bitmap;
    import flash.display.BitmapData;
    import flash.display.Sprite;
    import flash.filters.ColorMatrixFilter;
    import flash.geom.Matrix;
    import flash.geom.Point;
    import flash.geom.Rectangle;

    // Small bitmaps are drawn without the renderer. Compares this with display objects, which do need it.
    public class Test extends Sprite {
        private var source:BitmapData = new BitmapData(23, 17, true, 0);
        private var opaque:BitmapData = new BitmapData(23, 17, false, 0);

        public function Test() {
            for (var y:int = 0; y < 17; y++) {
                for (var x:int = 0; x < 23; x++) {
                    var alpha:int = (x + y) % 5 == 0 ? 0 : (x < 12 ? 255 : 40 + 12 * y);
                    var color:uint = (x * 11) << 16 | (y * 15) << 8 | (255 - x * y % 256);
                    source.setPixel32(x, y, alpha << 24 | color);
                    opaque.setPixel(x, y, color);
                }
            }

            compare("smaller", new Matrix(0.7, 0, 0, 0.7, 20, 13));
            compare("smaller, between pixels", new Matrix(0.7, 0, 0, 0.7, 20.4, 13.6));
            compare("larger", new Matrix(2.5, 0, 0, 1.8, 3, 2));
            compare("mirrored", new Matrix(-1, 0, 0, 1, 40, 10));
            compare("rotated", new Matrix(0.8, 0.6, -0.6, 0.8, 25, 8));
            compare("skewed", new Matrix(1.2, 0.3, 0.5, 0.9, 6.5, 4.5));
            compare("partly outside", new Matrix(1.5, 0, 0, 1.5, -9, 45.5));

            compareFilter("grey", [0.3, 0.6, 0.1, 0, 0, 0.3, 0.6, 0.1, 0, 0, 0.3, 0.6, 0.1, 0, 0, 0, 0, 0, 1, 0]);
            compareFilter("tint", [1, 0.4, 0, 0, 30, 0, 0.5, 0, 0, -20, 0.2, 0, 0.6, 0, 0, 0, 0, 0, 0.8, 0]);
            compareFilter("alpha from color", [0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0]);

            var target:BitmapData = background(true);
            target.draw(source, new Matrix(0, 0, 0, 0, 5, 5));
            trace("nothing to draw: " + difference(target, background(true)));
        }

        private function background(transparent:Boolean):BitmapData {
            var result:BitmapData = new BitmapData(60, 50, transparent, 0x80402010);
            result.fillRect(new Rectangle(15, 0, 20, 50), 0);
            result.fillRect(new Rectangle(30, 10, 20, 30), 0xFFAA5533);
            return result;
        }

        private function compare(name:String, matrix:Matrix):void {
            for each (var bitmap:BitmapData in [source, opaque]) {
                for each (var transparent:Boolean in [true, false]) {
                    var a:BitmapData = background(transparent);
                    a.draw(bitmap, matrix, null, null, null, true);
                    var b:BitmapData = background(transparent);
                    b.draw(new Bitmap(bitmap, "never", true), matrix);
                    check(name + (bitmap == source ? "" : ", opaque") + (transparent ? "" : ", onto opaque"), a, b);
                }
            }
        }

        private function compareFilter(name:String, values:Array):void {
            var filter:ColorMatrixFilter = new ColorMatrixFilter(values);
            var a:BitmapData = background(true);
            a.applyFilter(source, new Rectangle(2, 3, 18, 12), new Point(9, 30), filter);
            var b:BitmapData = background(true);
            // Too large to be done without the renderer
            var large:BitmapData = new BitmapData(300, 300, true, 0);
            large.copyPixels(source, source.rect, new Point(0, 0));
            var filtered:BitmapData = new BitmapData(300, 300, true, 0);
            filtered.applyFilter(large, large.rect, new Point(0, 0), filter);
            b.copyPixels(filtered, new Rectangle(2, 3, 18, 12), new Point(9, 30));
            check("filter: " + name, a, b);
            a = source.clone();
            a.applyFilter(a, a.rect, new Point(0, 0), filter);
            b = new BitmapData(23, 17, true, 0);
            b.copyPixels(filtered, b.rect, new Point(0, 0));
            check("filter in place: " + name, a, b);
        }

        private function check(name:String, a:BitmapData, b:BitmapData):void {
            var worst:int = difference(a, b);
            trace(name + ": " + (worst <= 3 ? "the same" : "off by " + worst));
        }

        // The largest difference of any color component, each multiplied with its alpha.
        private function difference(a:BitmapData, b:BitmapData):int {
            var result:int = 0;
            for (var y:int = 0; y < a.height; y++) {
                for (var x:int = 0; x < a.width; x++) {
                    var p:uint = a.getPixel32(x, y);
                    var q:uint = b.getPixel32(x, y);
                    var pa:int = p >>> 24;
                    var qa:int = q >>> 24;
                    result = Math.max(result, Math.abs(pa - qa));
                    for (var shift:int = 0; shift < 24; shift += 8) {
                        result = Math.max(result, Math.abs((p >> shift & 255) * pa - (q >> shift & 255) * qa) / 255);
                    }
                }
            }
            return result;
        }
    }
}
