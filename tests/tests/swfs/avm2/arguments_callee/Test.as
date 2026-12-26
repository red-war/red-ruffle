package {
    import flash.display.Sprite;

    // What methods can do with the function that they get along with their arguments.
    public class Test extends Sprite {}
}

class Base {
    public var calls:int = 0;

    public function add(a:*, b:*):* {
        trace("Base.add, " + arguments.length + " arguments");
        check(arguments, 2);
        if (++calls == 1) {
            trace("again: " + arguments.callee(a, "again"));
        }
        return a + b;
    }
}

class Derived extends Base {
    private var isMade:Boolean = false;

    public function Derived(a:*, b:* = 5, ...rest) {
        super();
        trace("Derived, " + rest.length + " more arguments");
        trace("rest has callee: " + ("callee" in rest) + ", " + rest.callee);
    }

    override public function add(a:*, b:*):* {
        return super.add(a, b);
    }
}

class Counting {
    public var calls:int = 0;

    public function Counting(a:* = null, b:* = null) {
        trace("Counting, " + arguments.length + " arguments, first: " + arguments[0]);
        calls++;
        check(arguments, 2);
        if (calls == 1) {
            // This runs the constructor for the same object
            trace("result: " + arguments.callee("x", "y", "z"));
            trace("calls: " + calls);
        }
    }
}

class Changing {
    public function Changing(change:String) {
        var args:* = arguments;
        trace("Changing: " + change);
        switch (change) {
            case "set":
                args.callee = "changed";
                break;
            case "delete":
                trace("deleted: " + delete args.callee);
                break;
            case "delete twice":
                delete args.callee;
                trace("deleted: " + delete args.callee);
                break;
            case "enumerable":
                args.setPropertyIsEnumerable("callee", true);
                break;
            case "other":
                args.other = 1;
                break;
            case "elements":
                args.push("pushed");
                args[4] = "last";
                break;
        }
        trace("has it: " + ("callee" in args) + ", " + args.hasOwnProperty("callee"));
        trace("enumerable: " + args.propertyIsEnumerable("callee"));
        trace("type: " + typeof args.callee + ", length: " + args.length);
        var names:Array = [];
        for (var name:String in args) names.push(name);
        trace("names: " + names.sort());
        var values:Array = [];
        for each (var value:* in args) values.push(typeof value);
        trace("values: " + values.sort());
    }
}

function check(args:*, length:int):void {
    trace("  has it: " + ("callee" in args) + ", " + args.hasOwnProperty("callee"));
    trace("  enumerable: " + args.propertyIsEnumerable("callee"));
    trace("  copy has it: " + args.slice().hasOwnProperty("callee"));
    trace("  same: " + (args.callee === args["cal" + "lee"]));
    trace("  type: " + typeof args.callee + ", parameters: " + (args.callee.length == length));
    trace("  has it: " + ("callee" in args) + ", " + args.hasOwnProperty("callee"));
    trace("  enumerable: " + args.propertyIsEnumerable("callee"));
    trace("  others: " + ("Callee" in args) + ", " + args.Callee);
}

new Counting();
new Counting(1, 2);
trace("sum: " + new Derived(1).add(3, 4));
trace("sum: " + new Derived(1, 2, 3, 4).add("a", "b"));
for each (var change:String in ["nothing", "set", "delete", "delete twice", "enumerable", "other", "elements"]) {
    new Changing(change);
}
