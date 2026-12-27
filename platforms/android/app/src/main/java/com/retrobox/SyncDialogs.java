package com.retrobox;

import android.app.AlertDialog;
import android.text.InputType;
import android.view.WindowManager;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import java.util.Arrays;
import java.util.concurrent.ArrayBlockingQueue;
import org.json.JSONArray;

/** The catalog worker waits for one answer. No disk or network access on the looper. */
final class SyncDialogs {
    private final MainActivity owner;
    private final ArrayBlockingQueue<String> answers = new ArrayBlockingQueue<>(1);
    private AlertDialog active;

    SyncDialogs(MainActivity owner) { this.owner = owner; }

    String ask(String page, String detail) throws InterruptedException {
        owner.runOnUiThread(() -> {
            if (owner.isFinishing() || owner.isDestroyed()) { answer(); return; }
            try { show(page, detail); }
            catch (RuntimeException failure) { answer(); }
        });
        return answers.take();
    }

    void close() {
        if (active != null) active.dismiss();
        answer();
    }

    private void answer(String... fields) {
        answers.offer(new JSONArray(Arrays.asList(fields)).toString());
    }

    private EditText field(LinearLayout parent, String hint, int type) {
        EditText input = new EditText(owner);
        input.setHint(hint);
        input.setSingleLine();
        input.setInputType(type);
        input.setSaveEnabled(false);
        input.setImportantForAutofill(EditText.IMPORTANT_FOR_AUTOFILL_NO);
        input.setImeOptions(android.view.inputmethod.EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
        parent.addView(input);
        return input;
    }

    private String slot(AlertDialog dialog) {
        int i=dialog.getListView().getCheckedItemPosition();
        return String.valueOf(i==0 ? 101 : i==1 ? 99 : i-2);
    }

    private void show(String page, String detail) {
        AlertDialog.Builder dialog = new AlertDialog.Builder(owner, R.style.RetroDialog)
                .setOnCancelListener(d -> answer()).setNegativeButton("取消", (d,i) -> answer());
        if (page.equals("search") || page.equals("rename")) {
            boolean search=page.equals("search");
            LinearLayout row=new LinearLayout(owner);
            int inset=(int)(20*owner.getResources().getDisplayMetrics().density);
            row.setPadding(inset,inset/2,inset,0);
            EditText entry=field(row,search ? "游戏名称、平台或摘要前缀" : "游戏名称",InputType.TYPE_CLASS_TEXT);
            entry.setLayoutParams(new LinearLayout.LayoutParams(-1,-2));
            entry.setText(detail);
            entry.selectAll();
            entry.setImeOptions(search ? android.view.inputmethod.EditorInfo.IME_ACTION_SEARCH : android.view.inputmethod.EditorInfo.IME_ACTION_DONE);
            dialog.setTitle(search ? "搜索游戏" : "修改游戏名称").setView(row)
                    .setPositiveButton(search ? "搜索" : "保存",(d,i)->answer(entry.getText().toString().trim()));
            if(search) dialog.setNeutralButton("清空",(d,i)->answer(""));
            entry.setOnEditorActionListener((v,action,e)->{
                if(action==android.view.inputmethod.EditorInfo.IME_ACTION_SEARCH || action==android.view.inputmethod.EditorInfo.IME_ACTION_DONE) {
                    active.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
                    return true;
                }
                return false;
            });
            entry.requestFocus();
        } else if (page.equals("settings")) {
            dialog.setTitle(detail).setItems(new String[]{"加入桌面配对", "配置 HTTPS WebDAV", "测试连接", "移除此设备"},
                    (d,i) -> answer(new String[]{"pair","account","test","remove"}[i]));
        } else if (page.equals("remove")) {
            dialog.setTitle("解除本机配对？").setMessage("清除本机密钥及同步账户，保留本地游戏和存档。请在桌面轮换密钥并撤销服务器授权。")
                    .setPositiveButton("解除配对", (d,i) -> answer("yes"));
        } else if (page.equals("backups")) {
            dialog.setTitle("恢复备份 · 按内容摘要选择").setItems(detail.split(","),(d,i) -> answer(String.valueOf(i)));
        } else if (page.equals("slots")) {
            String[] labels = new String[12];
            labels[0]="原生存档 SRAM"; labels[1]="自动档";
            for (int i=0;i<10;i++) labels[i+2]="手动槽位 " + i;
            dialog.setTitle("同步 · " + detail).setSingleChoiceItems(labels,0,null)
                    .setPositiveButton("同步", (d,i) -> answer(slot((AlertDialog)d)))
                    .setNeutralButton("冲突备份", (d,i) -> answer(slot((AlertDialog)d),"backup"));
        } else if (page.equals("conflict")) {
            dialog.setTitle("两端进度不同").setMessage(detail + "\n选择后会保留被替换的版本。取消则两端均不改动。")
                    .setPositiveButton("使用云端", (d,i) -> answer("remote"))
                    .setNeutralButton("保留本机", (d,i) -> answer("local"));
        } else {
            boolean pair = page.equals("pair");
            LinearLayout form = new LinearLayout(owner);
            form.setOrientation(LinearLayout.VERTICAL);
            int pad = (int)(20 * owner.getResources().getDisplayMetrics().density);
            form.setPadding(pad, pad/2, pad, 0);
            ScrollView scroll = new ScrollView(owner);
            scroll.addView(form);
            EditText address = field(form, pair ? "桌面局域网 IPv4 地址" : "https://…/dav",
                    InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
            EditText user = pair ? null : field(form, "用户名", InputType.TYPE_CLASS_TEXT);
            EditText secret = field(form, pair ? "六位配对码" : "WebDAV 密码", pair ?
                    InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_VARIATION_PASSWORD :
                    InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
            dialog.setTitle(pair ? "加入桌面配对" : "配置 WebDAV").setView(scroll)
                    .setPositiveButton(pair ? "配对" : "测试并保存", (d,i) ->
                            answer(address.getText().toString().trim(), user==null ? "" : user.getText().toString(),
                                    secret.getText().toString()));
        }
        active = dialog.create();
        if (page.equals("pair") || page.equals("account"))
            active.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        if(page.equals("search") || page.equals("rename"))
            active.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE);
        active.show();
    }
}
