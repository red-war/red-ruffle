package {
    import flash.display.Sprite;

    // Calls all kinds of functions often enough for their results to be kept, and makes sure that nobody can tell.
    public class Test extends Sprite {
        public function Test() {
            testChanges();
            testInheritedChanges();
            testInstances();
            testNesting();
            testArguments();
            testEffects();
            testObjects();
            testRandomNumbers();
            testOutsideWorld();
            testErrors();
            testConversions();
        }

        // Calls a function repeatedly, and reports the different results that came out of it, in order.
        private function report(label:String, f:Function, ...args):void {
            var results:Array = [];
            for (var i:int = 0; i < 40; i++) {
                var result:* = f.apply(null, args);
                if (results.length == 0 || results[results.length - 1] !== result) {
                    results.push(result);
                }
            }
            trace(label + ": " + results.join(", "));
        }

        private function testChanges():void {
            trace("// What a function has read changes");
            Items.setUp();
            report("at first", Items.sum);
            Items.list[1].amount = 50;
            report("slot of an element", Items.sum);
            Items.list[2] = new Item(1000);
            report("other element", Items.sum);
            Items.list.push(new Item(5000));
            report("push", Items.sum);
            Items.list.length = 2;
            report("length", Items.sum);
            Items.list.splice(0, 1);
            report("splice", Items.sum);
            Items.list = [new Item(3), new Item(4)];
            report("static variable", Items.sum);
            Items.list.unshift(new Item(70));
            report("unshift", Items.sum);
            Items.list.reverse();
            report("reverse", Items.first);
            Items.list.sortOn("amount", Array.NUMERIC);
            report("sortOn", Items.first);
            report("sorted copy", Items.describeSorted, "amount", Array.NUMERIC);
            Items.list[0].amount = 6000;
            report("slot of an element in a copy", Items.describeSorted, "amount", Array.NUMERIC);
            report("descending", Items.describeSorted, "amount", Array.NUMERIC | Array.DESCENDING);
            report("sorted by a getter", Items.describeSorted, "lastDigit", 0);
            Items.list[1].amount = 41;
            report("what a getter reads", Items.describeSorted, "lastDigit", 0);
            report("sorted with a function", Items.sumOfLargest, 1);
            Items.list[1].amount = 7000;
            report("what a function reads", Items.sumOfLargest, 1);
            Items.list.push(new Item(9));
            report("more elements", Items.sumOfLargest, 2);
            report("indices", Items.sortedIndices);
            Items.list[2].amount = 6500;
            report("other indices", Items.sortedIndices);
            report("shared array", Items.sortInPlace);
            Items.list.pop();
            report("shared array with fewer elements", Items.sortInPlace);
            delete Items.list[0];
            report("delete an element", Items.countHoles);
            Items.list[0] = new Item(8);
            report("fill the hole", Items.countHoles);
            Items.list[0].secret = 90;
            report("setter", Items.sum);
            Items.list[0]["amount"] = 91;
            report("slot by name", Items.sum);

            report("dynamic properties", Items.sumDynamic);
            Items.dynamicOnes.b = 200;
            report("dynamic property", Items.sumDynamic);
            Items.dynamicOnes.c = 3000;
            report("new dynamic property", Items.sumDynamic);
            delete Items.dynamicOnes.a;
            report("delete a dynamic property", Items.sumDynamic);
            Items.dynamicOnes.setPropertyIsEnumerable("b", false);
            report("not enumerable", Items.sumDynamic);
            Items.dynamicOnes[7] = 40000;
            report("numeric property", Items.sumDynamic);

            report("dictionary", Items.lookUp, Items.key);
            Items.dictionary[Items.key] = "two";
            report("entry of a dictionary", Items.lookUp, Items.key);
            delete Items.dictionary[Items.key];
            report("delete an entry", Items.lookUp, Items.key);
            Items.dictionary["name"] = "three";
            report("entry with a string", Items.lookUp, "name");

            report("vector", Items.sumVector);
            Items.vector[1] = 20;
            report("element of a vector", Items.sumVector);
            Items.vector.push(300);
            report("push to a vector", Items.sumVector);
            Items.vector.length = 1;
            report("length of a vector", Items.sumVector);

            report("function", Items.callStored, 5);
            Items.stored = function(x:int):int { return x * 100; };
            report("other function", Items.callStored, 5);
        }

        private function testInheritedChanges():void {
            trace("// What an object inherits changes");
            report("missing", Items.readMissing);
            Object.prototype.missing = "from Object";
            report("in Object.prototype", Items.readMissing);
            Loose.prototype.missing = "from Loose";
            report("in Loose.prototype", Items.readMissing);
            Items.loose.missing = "own";
            report("own", Items.readMissing);
            delete Items.loose.missing;
            report("own one deleted", Items.readMissing);
            delete Loose.prototype.missing;
            delete Object.prototype.missing;
            report("all deleted", Items.readMissing);
        }

        private function testInstances():void {
            trace("// Methods of instances");
            var a:Counter = new Counter(10);
            var b:Counter = new Counter(20);
            report("a", a.total);
            report("b", b.total);
            a.values[0]++;
            report("a changed", a.total);
            report("b didn't", b.total);
            b.factor = 3;
            report("b changed", b.total);
            var c:Counter = new SpecialCounter(30);
            report("overridden", c.total);
            c.factor = 5;
            report("overridden, changed", c.total);
        }

        private function testNesting():void {
            trace("// Functions that use other ones");
            report("inner", Nested.inner);
            report("outer", Nested.outer);
            Nested.values[3] = 1000;
            report("outer after a change for inner", Nested.outer);
            report("inner after that", Nested.inner);
            Nested.own = 7;
            report("outer after its own change", Nested.outer);
            report("recursive", Nested.fibonacci, 15);
        }

        private function testArguments():void {
            trace("// Arguments that look alike");
            report("int 1", Alike.describe, 1);
            report("Number 1.5", Alike.describe, 1.5);
            report("String 1", Alike.describe, "1");
            report("true", Alike.describe, true);
            report("null", Alike.describe, null);
            report("undefined", Alike.describe, undefined);
            report("NaN", Alike.describe, NaN);
            report("0", Alike.divide, 0);
            report("-0", Alike.divide, -0.0);
            var ab:String = "a";
            ab += "b";
            report("ab", Alike.describe, "ab");
            report("a + b", Alike.describe, ab);
            report("rest", Alike.countAll, 1, 2, 3);
            report("less rest", Alike.countAll, 1);
            report("defaults", Alike.withDefault);
            report("no defaults", Alike.withDefault, 5);
        }

        private function testEffects():void {
            trace("// Functions with effects");
            Effects.calls = 0;
            report("counts calls", Effects.countCall);
            trace(Effects.calls);
            var target:Object = {n: 0};
            for (var i:int = 0; i < 40; i++) Effects.changeArgument(target);
            trace("changes its argument: " + target.n);
            for (i = 0; i < 40; i++) Effects.appendTo(Effects.log);
            trace("appends: " + Effects.log.length);
            for (i = 0; i < 40; i++) Effects.throughSetter(i);
            trace("through a setter: " + Effects.setterCalls);
            for (i = 0; i < 40; i++) Effects.onlySometimes(i);
            trace("only sometimes: " + Effects.sometimes);
            for (i = 0; i < 40; i++) Effects.iterate();
            trace("through a callback: " + Effects.iterated);
            var bytes:int = 0;
            for (i = 0; i < 40; i++) bytes += Effects.readByte();
            trace("moves a position: " + bytes);
        }

        private function testObjects():void {
            trace("// Functions that return objects");
            var a:Object = Makers.make(3);
            for (var i:int = 0; i < 40; i++) a = Makers.make(3);
            var b:Object = Makers.make(3);
            trace("new ones each time: " + (a !== b));
            b.list[0] = "changed";
            trace(a.list.join() + " | " + b.list.join() + " | " + Makers.make(3).list.join());
            Items.setUp();
            a = Items.find(20);
            for (i = 0; i < 40; i++) a = Items.find(20);
            trace("existing one: " + (a === Items.find(20)) + ", " + (a === Items.list[1]));
            Items.list.splice(1, 1);
            trace("gone: " + Items.find(20));
            var f:Function = Makers.adder(5);
            for (i = 0; i < 40; i++) f = Makers.adder(i);
            trace("closures: " + f(1) + ", " + Makers.adder(5)(1));
            report("temporary objects", Makers.useTemporaryObjects, 6);
            report("temporary bytes", Makers.useTemporaryBytes, "abc");
            report("pieces of a string", Makers.split, "a,b,c");
            report("class as a value", Makers.construct, Item);
        }

        private function testRandomNumbers():void {
            trace("// Random numbers");
            var results:Object = {};
            for (var i:int = 0; i < 400; i++) results[Random.roll()] = true;
            var count:int = 0;
            for (var name:String in results) count++;
            trace("roll: " + (count > 50));
            var hits:int = 0;
            for (i = 0; i < 4000; i++) if (Random.isHit(50)) hits++;
            trace("half of the time: " + (hits > 1700 && hits < 2300));
            hits = 0;
            for (i = 0; i < 20000; i++) if (Random.isHit(1)) hits++;
            trace("seldom: " + (hits > 100 && hits < 300));
            for (i = 0; i < 400; i++) Random.disguised(i % 7);
            report("disguised", Random.disguised, 5);
            Random.base = 100;
            report("disguised, changed", Random.disguised, 5);
        }

        private function testOutsideWorld():void {
            trace("// What comes from elsewhere");
            for (var i:int = 0; i < 40; i++) Outside.width(this);
            graphics.beginFill(0);
            graphics.drawRect(0, 0, 50, 50);
            trace("width: " + Outside.width(this));
            x = 12;
            trace("x: " + Outside.position(this));
            for (i = 0; i < 40; i++) Outside.position(this);
            x = 13;
            trace("x: " + Outside.position(this));
            for (i = 0; i < 40; i++) Outside.children(this);
            addChild(new Sprite());
            trace("children: " + Outside.children(this));
            var start:int = Outside.time();
            while (Outside.time() == start) {}
            trace("time passes");
        }

        private function testErrors():void {
            trace("// Errors");
            var caught:int = 0;
            for (var i:int = 0; i < 40; i++) {
                try {
                    Errors.fail(i % 2 == 0);
                } catch (e:Error) {
                    caught++;
                }
            }
            trace("thrown: " + caught);
            report("caught inside", Errors.recover, 3);
            Errors.table = null;
            for (i = 0; i < 20; i++) {
                try {
                    Errors.recover(3);
                    Errors.readTable();
                } catch (e:Error) {
                    caught++;
                }
            }
            trace("null: " + caught);
            Errors.table = [1, 2, 3];
            report("no longer null", Errors.readTable);
        }

        private function testConversions():void {
            trace("// Conversions of objects");
            var chatty:Chatty = new Chatty();
            for (var i:int = 0; i < 40; i++) Conversions.join(chatty);
            trace("toString: " + chatty.calls);
            for (i = 0; i < 40; i++) Conversions.add(chatty);
            trace("valueOf: " + chatty.calls);
            report("date", Conversions.year, new Date(2020, 5));
        }
    }
}

import flash.display.Sprite;
import flash.utils.ByteArray;
import flash.utils.Dictionary;
import flash.utils.getTimer;

class Item {
    public var amount:int;

    public function Item(amount:int) {
        this.amount = amount;
    }

    public function set secret(value:int):void {
        this.amount = value;
    }

    public function get lastDigit():int {
        return amount % 10;
    }
}

dynamic class Loose {}

class Items {
    public static var list:Array;
    public static var dynamicOnes:Object;
    public static var dictionary:Dictionary;
    public static var key:Object = {};
    public static var vector:Vector.<int>;
    public static var loose:Loose = new Loose();
    public static var stored:Function = function(x:int):int { return x + 1; };

    public static function setUp():void {
        list = [new Item(10), new Item(20), new Item(30)];
        dynamicOnes = {a: 1, b: 2};
        dictionary = new Dictionary();
        dictionary[key] = "one";
        vector = new <int>[1, 2, 3];
    }

    // Has the functions here do enough for their results to be worth keeping
    public static function busy():int {
        var n:int = 0;
        for (var i:int = 0; i < 20; i++) n += i;
        return n - 190;
    }

    public static function sum():int {
        var result:int = busy();
        for each (var item:Item in list) {
            if (item != null) result += item.amount;
        }
        return result;
    }

    public static function first():int {
        return busy() + list[0].amount;
    }

    public static function describeSorted(name:String, options:int):String {
        busy();
        var copy:Array = list.concat();
        copy.sortOn(name, options);
        var result:String = "";
        for each (var item:Item in copy) result += item.amount + " ";
        return result;
    }

    public static function sumOfLargest(count:int):int {
        var result:int = busy();
        var entries:Array = [];
        for each (var item:Item in list) entries.push({value: item.amount});
        entries.sort(function(a:Object, b:Object):int { return b.value - a.value; });
        for (var i:int = 0; i < count; i++) result += entries[i].value;
        return result;
    }

    public static function sortedIndices():String {
        busy();
        var indices:Array = list.concat().sortOn("amount", Array.NUMERIC | Array.RETURNINDEXEDARRAY);
        var result:String = "";
        for each (var i:int in indices) result += i + " ";
        return result;
    }

    // Turns the order around each time
    public static function sortInPlace():int {
        busy();
        var before:int = list[0].amount;
        var isDescending:Boolean = before > list[list.length - 1].amount;
        list.sortOn("amount", Array.NUMERIC | (isDescending ? 0 : Array.DESCENDING));
        return before;
    }

    public static function countHoles():int {
        var result:int = busy();
        for (var i:int = 0; i < list.length; i++) if (list[i] === undefined) result++;
        return result;
    }

    public static function sumDynamic():int {
        var result:int = busy();
        for (var name:String in dynamicOnes) result += dynamicOnes[name];
        return result;
    }

    public static function lookUp(what:*):String {
        busy();
        return dictionary[what];
    }

    public static function sumVector():int {
        var result:int = busy();
        for (var i:int = 0; i < vector.length; i++) result += vector[i];
        return result;
    }

    public static function callStored(x:int):int {
        return stored(x) + busy();
    }

    public static function readMissing():String {
        busy();
        return loose.missing;
    }

    public static function find(amount:int):Item {
        busy();
        for each (var item:Item in list) if (item.amount == amount) return item;
        return null;
    }
}

class Counter {
    public var values:Array;
    public var factor:int = 1;

    public function Counter(start:int) {
        values = [start, start + 1];
    }

    public function total():int {
        var result:int = Items.busy();
        for each (var value:int in values) result += value * factor;
        return result;
    }
}

class SpecialCounter extends Counter {
    public function SpecialCounter(start:int) {
        super(start);
    }

    override public function total():int {
        return super.total() + 1;
    }
}

class Nested {
    public static var values:Array = [1, 2, 3, 4];
    public static var own:int = 0;

    public static function inner():int {
        var result:int = Items.busy();
        for each (var value:int in values) result += value;
        return result;
    }

    public static function outer():int {
        var result:int = own;
        for (var i:int = 0; i < 5; i++) result += inner();
        return result;
    }

    public static function fibonacci(n:int):int {
        return n < 2 ? n : fibonacci(n - 1) + fibonacci(n - 2);
    }
}

class Alike {
    public static function describe(value:*):String {
        Items.busy();
        return typeof value + " " + value;
    }

    public static function divide(value:Number):Number {
        Items.busy();
        return 1 / value;
    }

    public static function countAll(...rest):int {
        return Items.busy() + rest.length;
    }

    public static function withDefault(value:int = 3):int {
        return Items.busy() + value;
    }
}

class Effects {
    public static var calls:int = 0;
    public static var log:Array = [];
    public static var setterCalls:int = 0;
    public static var sometimes:int = 0;
    public static var iterated:int = 0;
    private static var bytes:ByteArray = null;

    public static function countCall():Boolean {
        Items.busy();
        calls++;
        return true;
    }

    public static function changeArgument(target:Object):void {
        Items.busy();
        target.n++;
    }

    public static function appendTo(list:Array):int {
        Items.busy();
        list.push(1);
        return 1;
    }

    public static function set value(v:int):void {
        setterCalls++;
    }

    public static function throughSetter(v:int):int {
        Items.busy();
        value = v;
        return 1;
    }

    public static function onlySometimes(v:int):int {
        Items.busy();
        if (v % 5 == 4) sometimes++;
        return v % 5;
    }

    public static function iterate():int {
        Items.busy();
        var list:Array = [1, 2];
        list.forEach(function(value:*, index:int, array:Array):void { iterated++; });
        return 1;
    }

    public static function readByte():int {
        if (bytes == null) {
            bytes = new ByteArray();
            for (var i:int = 0; i < 40; i++) bytes.writeByte(i);
            bytes.position = 0;
        }
        return Items.busy() + bytes.readByte();
    }
}

class Makers {
    public static function make(n:int):Object {
        var list:Array = [];
        for (var i:int = 0; i < n + 20; i++) if (i < n) list.push(i);
        return {list: list};
    }

    public static function adder(n:int):Function {
        Items.busy();
        return function(x:int):int { return x + n; };
    }

    public static function useTemporaryObjects(n:int):String {
        var list:Array = [Items.busy()];
        var names:Object = {};
        var numbers:Vector.<int> = new Vector.<int>();
        var known:Dictionary = new Dictionary();
        for (var i:int = 0; i < n; i++) {
            var item:Item = new Item(i * i);
            item.amount++;
            list[list.length] = item.amount;
            names["n" + i] = item;
            numbers.push(item.amount * 2);
            known[item] = i;
        }
        list.pop();
        list = list.concat([100]).slice(1);
        var add:Function = function(x:int):void { n += x; };
        add(1);
        delete names.n0;
        return list.length + " " + list[1] + " " + names.n3.amount + " " + names.n0 + " " + numbers[n - 2] + " " + known[names.n4] + " " + n;
    }

    public static function useTemporaryBytes(text:String):String {
        var bytes:ByteArray = new ByteArray();
        bytes.writeUTFBytes(text);
        bytes[0] = bytes[0] + Items.busy() + 1;
        bytes.position = 1;
        return bytes.readUnsignedByte() + " " + bytes.bytesAvailable + " " + bytes.length + " " + bytes;
    }

    public static function split(text:String):int {
        var pieces:Array = text.split(",");
        pieces.pop();
        return pieces.length + Items.busy();
    }

    public static function construct(type:Class):int {
        return new type(Items.busy() + 9).amount;
    }
}

class Random {
    public static var base:int = 10;

    public static function roll():int {
        return Items.busy() + int(Math.random() * 1000);
    }

    public static function isHit(chance:int):Boolean {
        Items.busy();
        return Math.random() * 100 < chance;
    }

    public static function disguised(value:int):int {
        var secret:Secret = new Secret(Items.busy() + value + base);
        return secret.value;
    }
}

class Secret {
    private var data:Object;

    public function Secret(value:int) {
        var key:int = Math.random() * 99999;
        data = {k: key, v: value ^ key};
    }

    public function get value():int {
        return data.v ^ data.k;
    }
}

class Outside {
    public static function width(sprite:Sprite):Number {
        return Items.busy() + sprite.width;
    }

    public static function position(sprite:Sprite):Number {
        return Items.busy() + sprite.x;
    }

    public static function children(sprite:Sprite):int {
        return Items.busy() + sprite.numChildren;
    }

    public static function time():int {
        return Items.busy() + getTimer();
    }
}

class Errors {
    public static var table:Array = [1];

    public static function fail(really:Boolean):int {
        Items.busy();
        if (really) throw new Error("on purpose");
        return 1;
    }

    public static function recover(n:int):int {
        Items.busy();
        try {
            fail(n > 2);
        } catch (e:Error) {
            return -n;
        }
        return n;
    }

    public static function readTable():int {
        return Items.busy() + table.length;
    }
}

class Chatty {
    public var calls:int = 0;

    public function toString():String {
        calls++;
        return "chatty";
    }

    public function valueOf():Object {
        calls++;
        return 1;
    }
}

class Conversions {
    public static function join(value:Object):String {
        Items.busy();
        return "a" + String(value);
    }

    public static function add(value:Object):Number {
        Items.busy();
        return Number(value) + 1;
    }

    public static function year(date:Date):Number {
        return Items.busy() + date.fullYear;
    }
}
