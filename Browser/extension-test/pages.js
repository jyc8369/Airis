"use strict";
// Shared test pages: the form page (inputs, select, dialog, iframes, delayed text) and its iframe.
module.exports = {
    "/inner.html": `<!doctype html><html><head><meta charset="utf-8"><title>Inner</title></head><body style="margin:4px"><label>안쪽입력 <input id="inner" type="text"></label> <button id="innerbtn" type="button" onclick="document.getElementById('innerres').textContent='안쪽클릭'">안쪽버튼</button><p id="innerres"></p><script>document.getElementById('inner').addEventListener('input',e=>document.getElementById('innerres').dataset.v=e.target.value)</script></body></html>`,
    "/form.html": `<!doctype html><html lang="ko"><head><meta charset="utf-8"><title>양식 페이지</title></head><body style="margin:8px;font-family:sans-serif">
<h1>입력 양식</h1>
<form id="f" onsubmit="event.preventDefault(); document.getElementById('result').textContent='제출됨:'+document.getElementById('name').value+'|'+document.getElementById('memo').value+'|'+document.getElementById('editor').textContent; return false;">
<label>이름 <input id="name" type="text"></label>
<p id="echo"></p>
<label>메모 <textarea id="memo"></textarea></label>
<div id="editor" contenteditable="true" role="textbox" aria-label="편집기" style="border:1px solid #999;min-height:20px"></div>
<label>과일 <select id="fruit"><option value="apple">사과</option><option value="banana">바나나</option><option value="cherry">체리</option></select></label>
<button id="submit" type="submit">전송</button>
</form>
<p id="result"></p>
<button id="alertBtn" type="button" onclick="alert('확인 필요')">알림 열기</button>
<a id="newtab" href="/next.html" target="_blank">새 탭 열기</a>
<div id="scrollbox" style="height:120px;overflow:auto;border:1px solid #333"><div style="height:600px">맨 위</div><button id="bottombtn" type="button">끝 버튼</button><div style="height:400px"></div></div>
<div id="marker" style="position:absolute;left:500px;top:20px;width:100px;height:50px;background:#ff0000"></div>
<button id="xybtn" type="button" style="position:absolute;left:300px;top:20px;width:120px;height:40px" onclick="document.getElementById('xyresult').textContent='xy clicked'">좌표 버튼</button>
<p id="xyresult"></p>
<button id="coverbtn" type="button" style="position:absolute;left:20px;top:700px;width:120px;height:40px" onclick="document.getElementById('covered').textContent='covered clicked'">가려진 버튼</button>
<div id="cover" style="position:absolute;left:0;top:690px;width:300px;height:100px;background:#fff"></div>
<p id="covered"></p>
<button id="hiddenbtn" type="button" onclick="document.getElementById('hiddenres').textContent='hidden clicked'">숨겨진 버튼</button>
<p id="hiddenres"></p>
<p id="late"></p>
<p id="gone">사라질 문구</p>
<p id="keylog"></p>
<iframe id="same" src="/inner.html" width="400" height="120"></iframe>
<iframe id="cross" src="__CROSS__" width="400" height="120"></iframe>
<div style="height:1200px"></div>
<script>
document.getElementById('name').addEventListener('input', e => { document.getElementById('echo').textContent = 'echo:' + e.target.value; });
document.addEventListener('keydown', e => { document.getElementById('keylog').textContent += (e.ctrlKey ? 'Ctrl+' : '') + (e.shiftKey ? 'Shift+' : '') + e.key + ' '; });
setTimeout(() => { document.getElementById('late').textContent = '지연된 문구 도착'; }, 1500);
setTimeout(() => { document.getElementById('gone').textContent = ''; }, 1200);
</script>
</body></html>`,
};
