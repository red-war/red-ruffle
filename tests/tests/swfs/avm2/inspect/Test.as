package {
    import flash.display.Bitmap;
    import flash.display.Shape;
    import flash.display.SimpleButton;
    import flash.display.Sprite;
    import flash.events.Event;
    import flash.filters.ColorMatrixFilter;
    import flash.text.TextField;

    // What games consist of, for tools to find their way around. In the compiled movie, every `_x` that is followed by a digit was replaced
    // by `_-`, which is what names look like that have been made unreadable.
    public class Test extends Sprite {
        public function Test() {
            var windows:Sprite = new Sprite();
            windows.name = "windows";
            addChild(windows);
            windows.addChild(new _x4kuWindow());

            // Everything behind the message is out of reach
            var shade:Shape = rectangle(200, 150, 0x000000);
            shade.alpha = 0.5;
            var cover:Sprite = new Sprite();
            cover.addChild(shade);
            addChild(cover);
            var message:Message = new Message();
            message.x = 60;
            message.y = 40;
            addChild(message);

            for (var i:int = 0; i < 3; i++) {
                addChild(new Unit(i + 1).picture);
            }

            addButton("go", "Go", 0).buttonMode = true;
            var gray:Array = [0.3, 0.6, 0.1, 0, 0];
            addButton("used", "Go again", 60).filters = [new ColorMatrixFilter(gray.concat(gray, gray, [0, 0, 0, 1, 0]))];

            // These are only told apart by what they say
            var labels:Array = ["Take 1/3", "Leave"];
            for (var j:int = 0; j < labels.length; j++) {
                var choice:Choice = new Choice(labels[j]);
                choice.x = 210 + j * 60;
                choice.y = 140;
                addChild(choice);
            }

            // An animation, which moves the next picture of a strip to where it can be seen
            var strip:Sprite = new Sprite();
            strip.name = "strip";
            strip.addChild(rectangle(1000, 20, 0x80c0ff));
            strip.x = -100;
            var animation:Sprite = new Sprite();
            animation.name = "animation";
            animation.x = 300;
            animation.y = 10;
            var hole:Shape = rectangle(20, 20, 0);
            animation.addChild(strip);
            animation.addChild(hole);
            strip.mask = hole;
            addChild(animation);

            // The button itself has no picture, only an area that can be clicked
            var picture:Shape = rectangle(30, 20, 0xc0c0c0);
            picture.x = 350;
            picture.y = 40;
            addChild(picture);
            var area:SimpleButton = new SimpleButton(null, null, null, rectangle(30, 20, 0));
            area.name = "area";
            area.x = 350;
            area.y = 40;
            addChild(area);

            // A click would get to the layer, because the pictures in front don't react
            var layer:Sprite = new Sprite();
            layer.name = "layer";
            layer.x = 330;
            layer.y = 150;
            var covered:Sprite = new Sprite();
            covered.name = "covered";
            covered.addChild(rectangle(10, 10, 0xc00000));
            covered.mouseEnabled = false;
            layer.addChild(rectangle(60, 60, 0x406080));
            layer.addChild(covered);
            var front:Sprite = new Sprite();
            front.addChild(rectangle(30, 30, 0x204060));
            front.mouseEnabled = false;
            front.mouseChildren = false;
            layer.addChild(front);
            addChild(layer);

            // Something to fill in, and what the movie makes of it
            var amount:TextField = textField("170");
            amount.name = "amount";
            amount.type = "input";
            amount.maxChars = 3;
            amount.restrict = "0-9";
            amount.mouseEnabled = true;
            amount.x = 350;
            amount.y = 80;
            addChild(amount);
            var doubled:TextField = textField("");
            doubled.name = "doubled";
            doubled.x = 350;
            doubled.y = 110;
            addChild(doubled);
            amount.addEventListener("change", function(event:Event):void {
                doubled.text = String(int(amount.text) * 2);
            });

            // Never stays empty
            var counter:TextField = textField("1");
            counter.name = "counter";
            counter.type = "input";
            counter.maxChars = 3;
            counter.mouseEnabled = true;
            counter.x = 350;
            counter.y = 130;
            addChild(counter);
            counter.addEventListener("change", function(event:Event):void {
                counter.text = String(Math.min(Math.max(int(counter.text), 1), 99));
            });

            // A list, where the order isn't what makes a row special
            var items:Array = ["Oil 5", "Metal", "Fuel 3/9", "Oil 7"];
            for (var k:int = 0; k < items.length; k++) {
                var item:Item = new Item(items[k]);
                item.name = "item" + k;
                item.x = 10 + k * 60;
                item.y = 260;
                addChild(item);
            }

            // A player and a non-player at the same level have the very same button.
            addChild(new _x5xy(34, 190));
            addChild(new Row(34, 215));
            addChild(new _x5xy(35, 240));
        }

        private function addButton(name:String, label:String, x:int):Sprite {
            var button:Sprite = new Sprite();
            button.name = name;
            button.x = 210 + x;
            button.y = 100;
            button.addChild(rectangle(50, 30, 0xffcc00));
            button.addChild(textField(label));
            addChild(button);
            return button;
        }
    }
}

import flash.display.Bitmap;
import flash.display.BitmapData;
import flash.display.Shape;
import flash.display.Sprite;
import flash.events.Event;
import flash.text.TextField;

function textField(content:String):TextField {
    var field:TextField = new TextField();
    field.text = content;
    field.width = 40;
    field.height = 20;
    field.mouseEnabled = false;
    return field;
}

function rectangle(width:int, height:int, color:uint):Shape {
    var shape:Shape = new Shape();
    shape.graphics.beginFill(color);
    shape.graphics.drawRect(0, 0, width, height);
    return shape;
}

class CloseIcon extends BitmapData {
    public function CloseIcon() {
        super(10, 10, false, 0xc00000);
    }
}

class Window extends Sprite {
    public function Window() {
        addChild(rectangle(120, 90, 0x204060));
        var close:Sprite = new Sprite();
        close.x = 105;
        close.y = 5;
        close.addChild(new Bitmap(new CloseIcon()));
        close.addEventListener("click", onClose);
        addChild(close);
    }

    private function onClose(event:Event):void {}
}

class _x4kuWindow extends Window {}

class Message extends Window {}

class Row extends Sprite {
    public var level:int;

    public function Row(n:int, top:int) {
        level = n;
        x = 270;
        y = top;
        var button:Sprite = new Sprite();
        button.name = "attackBtn";
        button.addChild(rectangle(40, 20, 0x006600));
        addChild(button);
    }
}

class WMListViewItem_CLIP extends Row {
    public function WMListViewItem_CLIP(n:int, top:int) { super(n, top); }
}

class _x5xy extends WMListViewItem_CLIP {
    public function _x5xy(n:int, top:int) { super(n, top); }
}

class Choice extends Sprite {
    public function Choice(label:String) {
        addChild(rectangle(50, 30, 0xffcc00));
        addChild(textField(label));
    }
}

class Item extends Sprite {
    private var title:TextField;

    public function Item(label:String) {
        addChild(rectangle(50, 30, 0x8080ff));
        title = textField(label);
        addChild(title);
        var check:Sprite = new Sprite();
        check.name = "check";
        check.x = 40;
        check.y = 20;
        check.addChild(rectangle(10, 10, 0xffffff));
        addChild(check);
    }
}

// Isn't on the stage itself, but handles the events of something that is.
class Unit {
    public var picture:Sprite = new Sprite();
    private var _type:int = 2;
    private var _id:int;
    private var _x9ab:int = 7;
    private var level:Level;
    private var data:Object;

    public function Unit(id:int) {
        _id = id;
        level = new Level(10 + id);
        data = {name: "oil well", stored: [5, id * 100], _x1c: true};
        picture.x = id * 60;
        picture.y = 200;
        picture.addChild(rectangle(40, 40, 0x808080));
        var hit:Sprite = new Sprite();
        hit.addChild(rectangle(30, 30, 0xff0000));
        hit.alpha = 0;
        hit.addEventListener("mouseDown", onMouseDown);
        picture.addChild(hit);
    }

    private function onMouseDown(event:Event):void {}
}

// Makes it harder to find the number in memory.
class Level {
    private var secret:int;

    public function Level(value:int) {
        secret = value ^ 0x5555;
    }

    public function get value():int {
        return secret ^ 0x5555;
    }
}
